use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

fn code(token: &str, words: [&str; 3]) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(token.as_bytes()) else { return String::new() };
    mac.update(words.join(" ").as_bytes());
    mac.finalize().into_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn host_proof(token: &str, page: &str, nonce: &str) -> String {
    code(token, ["host", page, nonce])
}

pub fn page_proof(token: &str, path: &str, nonce: &str) -> String {
    code(token, ["page", path, nonce])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_the_published_one() {
        let known = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
        assert_eq!(code("Jefe", ["what do", "ya want", "for nothing?"]), known);
    }

    #[test]
    fn a_proof_fits_one_token_one_side_and_one_number() {
        let host = host_proof("a", "/ws", "1");
        assert_eq!(host.len(), 64);
        assert_eq!(host, host_proof("a", "/ws", "1"));
        for other in [
            page_proof("a", "/ws", "1"),
            host_proof("b", "/ws", "1"),
            host_proof("a", "/ws", "2"),
            host_proof("a", "/debug/shot", "1"),
        ] {
            assert_ne!(host, other);
        }
    }
}
