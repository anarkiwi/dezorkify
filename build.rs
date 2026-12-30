use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn hash_sources(path: &Path, hash: &mut Sha256) {
    if path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir()
                || matches!(
                    entry.extension().and_then(|e| e.to_str()),
                    Some("rs" | "cpp" | "h" | "td" | "sh")
                )
            {
                hash_sources(&entry, hash);
            }
        }
    } else {
        let bytes = fs::read(path).unwrap();
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
}

fn main() {
    let mut hash = Sha256::new();
    for path in ["Cargo.toml", "Cargo.lock", "build.rs", "src", "mlir"] {
        println!("cargo:rerun-if-changed={path}");
        if Path::new(path).exists() {
            hash_sources(Path::new(path), &mut hash);
        }
    }
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=DEZORKIFY_REVISION=sha256:{digest}");
}
