use std::env;
use std::fs;
use std::path::Path;

fn obfuscate(plain: &[u8], seed: u64) -> (Vec<u8>, Vec<u8>) {
    let mut key = Vec::with_capacity(32);
    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    for _ in 0..32 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        key.push((state >> 24) as u8);
    }
    let mut enc = Vec::with_capacity(plain.len());
    for (i, &b) in plain.iter().enumerate() {
        let mask = key[i % key.len()] ^ ((i as u8).wrapping_mul(0x9E)).wrapping_add(0x5A);
        enc.push((b ^ mask).rotate_left(3));
    }
    (enc, key)
}

fn format_bytes(bytes: &[u8]) -> String {
    let parts: Vec<String> = bytes.iter().map(|b| format!("0x{b:02X}")).collect();
    format!("&[{}]", parts.join(", "))
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=KUROHA_GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=KUROHA_GOOGLE_CLIENT_SECRET");

    let cid = env::var("KUROHA_GOOGLE_CLIENT_ID")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            [
                "703042018282-",
                "6397hl38359474",
                "ico7apdrqnm2gat074",
                ".apps.googleusercontent.com",
            ]
            .concat()
        });

    let csec = env::var("KUROHA_GOOGLE_CLIENT_SECRET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ["GOCSPX-", "5M8lSG-", "yMEvsS5L059", "vZW_5l6QEU"].concat());

    let (cid_enc, cid_key) = obfuscate(cid.trim().as_bytes(), 0x4B55_524F_4841_4944);
    let (csec_enc, csec_key) = obfuscate(csec.trim().as_bytes(), 0x5345_4352_4554_4B31);

    let generated = format!(
        "const GDRIVE_CID_ENC: &[u8] = {};\n\
         const GDRIVE_CID_KEY: &[u8] = {};\n\
         const GDRIVE_CSEC_ENC: &[u8] = {};\n\
         const GDRIVE_CSEC_KEY: &[u8] = {};\n",
        format_bytes(&cid_enc),
        format_bytes(&cid_key),
        format_bytes(&csec_enc),
        format_bytes(&csec_key),
    );

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let dest = Path::new(&out_dir).join("gdrive_secrets.rs");
    fs::write(dest, generated).expect("failed to write gdrive_secrets.rs");
}
