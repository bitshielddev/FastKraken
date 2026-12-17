use super::{
    trouble::{Kind, Trouble, clean, held, plain, shape},
    wire::ISSUER,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{
    Algorithm, DecodingKey, DecodingKeyKind, EncodingKey, Validation,
    crypto::{CryptoProvider, JwtSigner, JwtVerifier, KeyUtils},
    decode, decode_header,
    errors::{Error, ErrorKind},
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::OnceLock;

const LEEWAY: u64 = 5;
const LONGEST: usize = 64 * 1024;
const MAILBOX: usize = 254;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) subject: String,
    pub(crate) email: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    aud: Value,
    azp: Option<String>,
    nonce: Option<String>,
    #[serde(default)]
    iat: Value,
    #[serde(default)]
    email: Value,
}

struct Rsa {
    n: Vec<u8>,
    e: Vec<u8>,
}

impl signature::Verifier<Vec<u8>> for Rsa {
    fn verify(&self, message: &[u8], signed: &Vec<u8>) -> Result<(), signature::Error> {
        let key = ring::signature::RsaPublicKeyComponents { n: &self.n, e: &self.e };
        key.verify(&ring::signature::RSA_PKCS1_2048_8192_SHA256, message, signed).map_err(|_| signature::Error::new())
    }
}

impl JwtVerifier for Rsa {
    fn algorithm(&self) -> Algorithm {
        Algorithm::RS256
    }
}

fn verifier(algorithm: &Algorithm, key: &DecodingKey) -> Result<Box<dyn JwtVerifier>, Error> {
    match (algorithm, key.kind()) {
        (Algorithm::RS256, DecodingKeyKind::RsaModulusExponent { n, e }) => Ok(Box::new(Rsa { n: n.clone(), e: e.clone() })),
        _ => Err(ErrorKind::InvalidAlgorithm.into()),
    }
}

fn signer(_: &Algorithm, _: &EncodingKey) -> Result<Box<dyn JwtSigner>, Error> {
    Err(ErrorKind::InvalidAlgorithm.into())
}

static RING: CryptoProvider = CryptoProvider { signer_factory: signer, verifier_factory: verifier, key_utils: KeyUtils::new_unimplemented() };

fn ready() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let _ = RING.install_default();
    });
}

fn untrusted(why: &str, told: impl Into<String>) -> Trouble {
    let what = format!("FastKraken could not be sure who signed in, so nothing was saved. {why}");
    Trouble::new(Kind::Unsafe, what, "Try again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.").answered(told)
}

fn part(token: &str, index: usize) -> Value {
    let bytes = token.split('.').nth(index).and_then(|part| URL_SAFE_NO_PAD.decode(part).ok());
    bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn word(value: &Value) -> String {
    match value {
        Value::String(text) => Some(clean(text, &[])).filter(|text| !text.is_empty()).unwrap_or_else(|| "nothing".to_owned()),
        Value::Array(values) => values.iter().take(4).map(word).collect::<Vec<_>>().join(" and "),
        Value::Null => "nothing".to_owned(),
        _ => "something else than text".to_owned(),
    }
}

fn signing_key(token: &str, keys: &Value) -> Result<DecodingKey, Trouble> {
    let raw = part(token, 0);
    let (signed, named) = (format!("It names the algorithm {}.", word(&raw["alg"])), format!("It names the key {}.", word(&raw["kid"])));
    let odd = "The identity was signed in a way OpenAI does not document.";
    let header = decode_header(token).map_err(|_| if raw["alg"].is_string() { untrusted(odd, signed.clone()) } else { untrusted("The answer held no readable identity.", shape("Its header", &raw)) })?;
    if header.alg != Algorithm::RS256 {
        return Err(untrusted(odd, signed));
    }
    let id = header.kid.filter(|id| !id.is_empty()).ok_or_else(|| untrusted("The identity did not name its signing key.", shape("Its header", &raw)))?;
    let listed = keys["keys"].as_array().ok_or_else(|| untrusted("OpenAI's list of signing keys was not in the form FastKraken expects.", held(keys)))?;
    let allowed = |key: &&Value, name: &str, wanted: &str| key[name].as_str().is_none_or(|value| value == wanted);
    let key = listed.iter().find(|key| key["kid"] == id.as_str() && key["kty"] == "RSA" && allowed(key, "use", "sig") && allowed(key, "alg", "RS256"));
    let key = key.ok_or_else(|| {
        let others = listed.iter().take(6).map(|key| format!("{} ({})", word(&key["kid"]), word(&key["kty"]))).collect::<Vec<_>>().join(", ");
        untrusted("The identity was signed with a key OpenAI does not list for this.", format!("{named} OpenAI lists: {}.", if others.is_empty() { "none" } else { &others }))
    })?;
    let part = |name: &str| key[name].as_str().unwrap_or_default();
    DecodingKey::from_rsa_components(part("n"), part("e")).map_err(|_| untrusted("OpenAI's signing key could not be read.", shape("The key", key)))
}

pub(super) fn verified(token: &str, keys: &Value, client: &str, nonce: &str) -> Result<Identity, Trouble> {
    ready();
    if token.len() > LONGEST {
        return Err(untrusted("The identity was far too long.", format!("It was {} bytes.", token.len())));
    }
    let key = signing_key(token, keys)?;
    let mut rules = Validation::new(Algorithm::RS256);
    rules.leeway = LEEWAY;
    rules.set_issuer(&[ISSUER]);
    rules.set_audience(&[client]);
    rules.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
    let raw = part(token, 1);
    let shaped = || shape("The identity", &raw);
    let claims = decode::<Claims>(token, &key, &rules).map_err(|error| why(&error, token, &raw, client))?.claims;
    let several = claims.aud.as_array().is_some_and(|audience| audience.len() > 1);
    if claims.azp.as_deref().map_or(several, |party| party != client) {
        return Err(untrusted("The identity was made for another app as well.", format!("It is for {}, and azp names {}. This registration is {client}.", word(&raw["aud"]), word(&raw["azp"]))));
    }
    if claims.iat.as_f64().is_none() {
        return Err(untrusted("The identity did not say when it was made.", shaped()));
    }
    if claims.nonce.as_deref() != Some(nonce) {
        return Err(untrusted("The identity belonged to another sign-in.", if claims.nonce.is_some() { "Its nonce was not the one FastKraken sent.".to_owned() } else { shaped() }));
    }
    if claims.sub.trim().is_empty() {
        return Err(untrusted("The identity named no account.", "Its sub was empty."));
    }
    let email = claims.email.as_str().map(|email| plain(email).trim().chars().take(MAILBOX).collect::<String>()).filter(|email| email.contains('@'));
    Ok(Identity { subject: claims.sub, email })
}

fn why(error: &Error, token: &str, raw: &Value, client: &str) -> Trouble {
    match error.kind() {
        ErrorKind::InvalidSignature => untrusted("The identity's signature was wrong.", format!("It names the key {}.", word(&part(token, 0)["kid"]))),
        ErrorKind::InvalidIssuer => untrusted("The identity did not come from OpenAI's sign-in service.", format!("It came from {}. FastKraken expects {ISSUER}.", word(&raw["iss"]))),
        ErrorKind::InvalidAudience => untrusted("The identity was made for another app.", format!("It is for {}. This registration is {client}.", word(&raw["aud"]))),
        ErrorKind::ExpiredSignature => {
            let late = super::office::now().saturating_sub(raw["exp"].as_f64().unwrap_or_default() as u64);
            let trouble = untrusted("The identity had already expired.", format!("It ended {late} seconds ago by this computer's clock."));
            Trouble { next: "Check the date and time of this computer, then try again.".to_owned(), ..trouble }
        }
        ErrorKind::MissingRequiredClaim(_) | ErrorKind::InvalidClaimFormat(_) | ErrorKind::Json(_) => untrusted("The identity left out something OpenAI documents.", shape("The identity", raw)),
        _ => untrusted("The identity could not be read.", shape("The identity", raw)),
    }
}
