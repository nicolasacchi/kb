//! What a push service and a browser ask of a sender: the message encryption
//! of RFC 8291 (`aes128gcm`, RFC 8188) and the signed sender identity of
//! RFC 8292 (VAPID). Pure: no network, no clock, no file.
//!
//! The push service carries the message and cannot read it: only the browser
//! that made the subscription holds the private key it is encrypted for.

use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use aws_lc_rs::agreement::{agree, PrivateKey, UnparsedPublicKey, ECDH_P256};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::hmac;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

/// An uncompressed P-256 point.
pub(crate) const POINT_LEN: usize = 65;
/// The browser's authentication secret.
pub(crate) const AUTH_LEN: usize = 16;
const SALT_LEN: usize = 16;
/// The record size named in the header; every message here is one short record.
const RECORD_SIZE: u32 = 4096;
/// Seconds a signature is good for (the standard allows a day at most).
const SIGNATURE_LIFE_SECS: i64 = 12 * 3600;
/// Who a push service can turn to about these messages.
const CONTACT: &str = "https://github.com/nicolasacchi/kb";

/// The two values of a browser's subscription that a message is encrypted for.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Recipient {
    pub key: [u8; POINT_LEN],
    pub auth: [u8; AUTH_LEN],
}

impl Recipient {
    /// From the base64url text a browser gives; `None` for anything that is not
    /// an uncompressed point and a 16 byte secret.
    pub(crate) fn parse(p256dh: &str, auth: &str) -> Option<Self> {
        let key: [u8; POINT_LEN] = from_b64(p256dh)?.try_into().ok()?;
        let auth: [u8; AUTH_LEN] = from_b64(auth)?.try_into().ok()?;
        (key[0] == 4).then_some(Self { key, auth })
    }
}

/// Browsers write base64url without padding; some libraries add it.
pub(crate) fn from_b64(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

pub(crate) fn to_b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hmac256(key: &[u8], data: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
}

/// HKDF-Expand for an output of at most one hash: the first block.
fn expand(prk: &[u8], info: &[u8]) -> hmac::Tag {
    let mut block = Vec::with_capacity(info.len() + 1);
    block.extend_from_slice(info);
    block.push(1);
    hmac256(prk, &block)
}

/// `plain` as the body of one push message for `to`.
pub(crate) fn encrypt(to: &Recipient, plain: &[u8]) -> Result<Vec<u8>, Unspecified> {
    let mut salt = [0u8; SALT_LEN];
    getrandom::fill(&mut salt).map_err(|_| Unspecified)?;
    seal(to, plain, &salt, &PrivateKey::generate(&ECDH_P256)?)
}

/// [`encrypt`] with the salt and the sender's one-time key given.
fn seal(
    to: &Recipient,
    plain: &[u8],
    salt: &[u8; SALT_LEN],
    own: &PrivateKey,
) -> Result<Vec<u8>, Unspecified> {
    let own_public = own.compute_public_key()?;
    let own_public = own_public.as_ref();
    let theirs = UnparsedPublicKey::new(&ECDH_P256, &to.key[..]);
    let input_key = agree(own, theirs, Unspecified, |shared| {
        let mut info = b"WebPush: info\0".to_vec();
        info.extend_from_slice(&to.key);
        info.extend_from_slice(own_public);
        Ok(expand(hmac256(&to.auth, shared).as_ref(), &info))
    })?;
    let prk = hmac256(salt, input_key.as_ref());
    let content_key = expand(prk.as_ref(), b"Content-Encoding: aes128gcm\0");
    let nonce = expand(prk.as_ref(), b"Content-Encoding: nonce\0");

    // The last (here the only) record ends with a 2 and no padding.
    let mut record = Vec::with_capacity(plain.len() + 1 + AES_128_GCM.tag_len());
    record.extend_from_slice(plain);
    record.push(2);
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &content_key.as_ref()[..16])?)
        .seal_in_place_append_tag(
            Nonce::try_assume_unique_for_key(&nonce.as_ref()[..12])?,
            Aad::empty(),
            &mut record,
        )?;

    let mut body = Vec::with_capacity(SALT_LEN + 5 + own_public.len() + record.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(own_public.len() as u8);
    body.extend_from_slice(own_public);
    body.extend_from_slice(&record);
    Ok(body)
}

/// A new sender key, as the PKCS#8 document to keep.
pub(crate) fn new_sender_key() -> Result<Vec<u8>, Unspecified> {
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())?;
    Ok(doc.as_ref().to_vec())
}

/// The key this daemon signs its messages with. A subscription is bound to it.
pub(crate) struct Sender(EcdsaKeyPair);

impl Sender {
    pub(crate) fn from_pkcs8(doc: &[u8]) -> Result<Self, Unspecified> {
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, doc)
            .map(Self)
            .map_err(|_| Unspecified)
    }

    /// What a browser subscribes with (`applicationServerKey`).
    pub(crate) fn public_key(&self) -> String {
        to_b64(self.0.public_key().as_ref())
    }

    /// The `Authorization` header for one push service (`origin`).
    pub(crate) fn authorization(&self, origin: &str, now_unix: i64) -> Result<String, Unspecified> {
        let claims = serde_json::json!({
            "aud": origin,
            "exp": now_unix + SIGNATURE_LIFE_SECS,
            "sub": CONTACT,
        });
        let unsigned = format!(
            "{}.{}",
            to_b64(br#"{"typ":"JWT","alg":"ES256"}"#),
            to_b64(claims.to_string().as_bytes()),
        );
        let signature = self.0.sign(&SystemRandom::new(), unsigned.as_bytes())?;
        Ok(format!(
            "vapid t={unsigned}.{}, k={}",
            to_b64(signature.as_ref()),
            self.public_key(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{UnparsedPublicKey as VerifyKey, ECDSA_P256_SHA256_FIXED};

    /// RFC 8291, section 5 and appendix A.
    #[test]
    fn encrypts_the_example_of_the_standard() {
        let to = Recipient::parse(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
        )
        .unwrap();
        let salt: [u8; SALT_LEN] = from_b64("DGv6ra1nlYgDCS1FRnbzlw")
            .unwrap()
            .try_into()
            .unwrap();
        let own = PrivateKey::from_private_key(
            &ECDH_P256,
            &from_b64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap(),
        )
        .unwrap();
        let body = seal(
            &to,
            b"When I grow up, I want to be a watermelon",
            &salt,
            &own,
        )
        .unwrap();
        assert_eq!(
            to_b64(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml\
             mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT\
             pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn two_messages_never_share_a_salt_or_a_key() {
        let to = Recipient::parse(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
        )
        .unwrap();
        let (a, b) = (encrypt(&to, b"x").unwrap(), encrypt(&to, b"x").unwrap());
        assert_ne!(a[..SALT_LEN], b[..SALT_LEN]);
        let key = SALT_LEN + 5..SALT_LEN + 5 + POINT_LEN;
        assert_ne!(a[key.clone()], b[key]);
    }

    #[test]
    fn a_recipient_is_a_point_and_a_secret() {
        let point = to_b64(&[4u8; POINT_LEN]);
        let auth = to_b64(&[7u8; AUTH_LEN]);
        assert!(Recipient::parse(&point, &auth).is_some());
        assert!(Recipient::parse(&format!("{point}="), &auth).is_some());
        for (key, secret) in [
            (to_b64(&[2u8; POINT_LEN]), auth.clone()),
            (to_b64(&[4u8; POINT_LEN - 1]), auth.clone()),
            (point.clone(), to_b64(&[7u8; AUTH_LEN + 1])),
            ("not base64!".to_string(), auth.clone()),
            (point, String::new()),
        ] {
            assert!(Recipient::parse(&key, &secret).is_none(), "{key} {secret}");
        }
    }

    #[test]
    fn a_signature_names_the_service_and_verifies_with_the_public_key() {
        let sender = Sender::from_pkcs8(&new_sender_key().unwrap()).unwrap();
        let header = sender
            .authorization("https://push.example.net", 1_000)
            .unwrap();
        let (token, key) = header
            .strip_prefix("vapid t=")
            .and_then(|r| r.split_once(", k="))
            .unwrap();
        assert_eq!(key, sender.public_key());
        let (unsigned, signature) = token.rsplit_once('.').unwrap();
        VerifyKey::new(&ECDSA_P256_SHA256_FIXED, from_b64(key).unwrap())
            .verify(unsigned.as_bytes(), &from_b64(signature).unwrap())
            .unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&from_b64(unsigned.split_once('.').unwrap().1).unwrap())
                .unwrap();
        assert_eq!(claims["aud"], "https://push.example.net");
        assert_eq!(claims["exp"], 1_000 + SIGNATURE_LIFE_SECS);
        assert!(claims["sub"].as_str().unwrap().starts_with("https://"));
    }

    #[test]
    fn a_damaged_sender_key_is_refused() {
        assert!(Sender::from_pkcs8(b"nonsense").is_err());
    }
}
