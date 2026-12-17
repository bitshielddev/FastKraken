use super::{
    trouble::{Kind, Trouble, clean},
    wire::ISSUER,
};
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

fn untrusted(why: &str, next: &str) -> Trouble {
    let what = format!("FastKraken could not be sure who signed in, so nothing was saved. {why}");
    Trouble::new(Kind::Unsafe, what, if next.is_empty() { "Try again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service." } else { next })
}

fn signing_key(token: &str, keys: &Value) -> Result<DecodingKey, Trouble> {
    let header = decode_header(token).map_err(|_| untrusted("The answer held no readable identity.", ""))?;
    if header.alg != Algorithm::RS256 {
        return Err(untrusted("The identity was signed in a way OpenAI does not document.", ""));
    }
    let id = header.kid.filter(|id| !id.is_empty()).ok_or_else(|| untrusted("The identity did not name its signing key.", ""))?;
    let listed = keys["keys"].as_array().ok_or_else(|| untrusted("OpenAI's list of signing keys was empty.", ""))?;
    let allowed = |key: &&Value, name: &str, wanted: &str| key[name].as_str().is_none_or(|value| value == wanted);
    let key = listed.iter().find(|key| key["kid"] == id.as_str() && key["kty"] == "RSA" && allowed(key, "use", "sig") && allowed(key, "alg", "RS256"));
    let key = key.ok_or_else(|| untrusted("The identity was signed with a key OpenAI does not list.", ""))?;
    let part = |name: &str| key[name].as_str().unwrap_or_default();
    DecodingKey::from_rsa_components(part("n"), part("e")).map_err(|_| untrusted("OpenAI's signing key could not be read.", ""))
}

pub(super) fn verified(token: &str, keys: &Value, client: &str, nonce: &str) -> Result<Identity, Trouble> {
    ready();
    if token.len() > LONGEST {
        return Err(untrusted("The identity was far too long.", ""));
    }
    let key = signing_key(token, keys)?;
    let mut rules = Validation::new(Algorithm::RS256);
    rules.leeway = LEEWAY;
    rules.set_issuer(&[ISSUER]);
    rules.set_audience(&[client]);
    rules.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
    let claims = decode::<Claims>(token, &key, &rules).map_err(|error| why(&error))?.claims;
    let several = claims.aud.as_array().is_some_and(|audience| audience.len() > 1);
    if claims.azp.as_deref().map_or(several, |party| party != client) {
        return Err(untrusted("The identity was made for another app as well.", ""));
    }
    if claims.iat.as_f64().is_none() {
        return Err(untrusted("The identity did not say when it was made.", ""));
    }
    if claims.nonce.as_deref() != Some(nonce) {
        return Err(untrusted("The identity belonged to another sign-in.", ""));
    }
    if claims.sub.trim().is_empty() {
        return Err(untrusted("The identity named no account.", ""));
    }
    let email = claims.email.as_str().map(|email| clean(email, &[])).filter(|email| email.contains('@'));
    Ok(Identity { subject: claims.sub, email })
}

fn why(error: &Error) -> Trouble {
    match error.kind() {
        ErrorKind::InvalidSignature => untrusted("The identity's signature was wrong.", ""),
        ErrorKind::InvalidIssuer => untrusted("The identity did not come from OpenAI's sign-in service.", ""),
        ErrorKind::InvalidAudience => untrusted("The identity was made for another app.", ""),
        ErrorKind::ExpiredSignature => untrusted("The identity had already expired.", "Check the date and time of this computer, then try again."),
        ErrorKind::MissingRequiredClaim(_) | ErrorKind::InvalidClaimFormat(_) | ErrorKind::Json(_) => untrusted("The identity left out something OpenAI documents.", ""),
        _ => untrusted("The identity could not be read.", ""),
    }
}
