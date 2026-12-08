use crate::error::{Result, SourceError};
use crate::model::{IndexPayload, SignedIndex};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;

/// Generate a fresh Ed25519 keypair, returning `(secret_key_b64, public_key_b64)`.
pub fn generate_keypair() -> (String, String) {
    let signing_key = SigningKey::generate(&mut OsRng);
    let verifying_key = signing_key.verifying_key();
    (
        B64.encode(signing_key.to_bytes()),
        B64.encode(verifying_key.to_bytes()),
    )
}

/// Sign an `IndexPayload` into a `SignedIndex` using a base64-encoded 32-byte Ed25519 secret key.
pub fn sign_index(payload: &IndexPayload, secret_key_b64: &str) -> Result<SignedIndex> {
    let sk_bytes = B64
        .decode(secret_key_b64.trim())
        .map_err(|e| SourceError::Crypto(format!("invalid secret key base64: {e}")))?;
    let sk_arr: [u8; 32] = sk_bytes
        .try_into()
        .map_err(|_| SourceError::Crypto("secret key must be 32 bytes".into()))?;
    let signing_key = SigningKey::from_bytes(&sk_arr);

    let json_bytes = serde_json::to_vec(payload)
        .map_err(|e| SourceError::Crypto(format!("failed to serialize index payload: {e}")))?;
    let data_b64 = B64.encode(&json_bytes);
    let sig: Signature = signing_key.sign(data_b64.as_bytes());

    Ok(SignedIndex {
        data: data_b64,
        sig: B64.encode(sig.to_bytes()),
    })
}

/// Verify a `SignedIndex` against a base64-encoded 32-byte Ed25519 public key and decode its payload.
pub fn verify_and_decode_index(
    signed: &SignedIndex,
    public_key_b64: &str,
) -> Result<IndexPayload> {
    let pk_bytes = B64
        .decode(public_key_b64.trim())
        .map_err(|e| SourceError::Crypto(format!("invalid public key base64: {e}")))?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| SourceError::Crypto("public key must be 32 bytes".into()))?;
    let verifying_key = VerifyingKey::from_bytes(&pk_arr)
        .map_err(|e| SourceError::Crypto(format!("invalid Ed25519 public key: {e}")))?;

    let sig_bytes = B64
        .decode(signed.sig.trim())
        .map_err(|e| SourceError::Crypto(format!("invalid signature base64: {e}")))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| SourceError::Crypto("signature must be 64 bytes".into()))?;
    let signature = Signature::from_bytes(&sig_arr);

    verifying_key
        .verify(signed.data.as_bytes(), &signature)
        .map_err(|e| SourceError::Crypto(format!("signature verification failed: {e}")))?;

    let raw_json = B64
        .decode(signed.data.trim())
        .map_err(|e| SourceError::Crypto(format!("invalid payload base64: {e}")))?;
    serde_json::from_slice(&raw_json)
        .map_err(|e| SourceError::Crypto(format!("invalid index JSON payload: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_sign_and_verify() {
        let (sk, pk) = generate_keypair();
        let payload = IndexPayload {
            version: 1,
            generated_at: "2026-12-05T00:00:00Z".into(),
            sources: vec![],
        };
        let signed = sign_index(&payload, &sk).unwrap();
        let decoded = verify_and_decode_index(&signed, &pk).unwrap();
        assert_eq!(decoded.version, 1);

        let mut tampered = signed.clone();
        tampered.data.push('A');
        assert!(verify_and_decode_index(&tampered, &pk).is_err());
    }
}
