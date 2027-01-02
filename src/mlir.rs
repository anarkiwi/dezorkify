//! Find the optimizer of LLVM 22 and the plugin that `mlir/build.sh` made.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    major: u32,
    prefix: Vec<String>,
    tools: BTreeMap<String, PathBuf>,
    plugins: [PathBuf; 1],
    mlir_args: [String; 2],
    sha256: BTreeMap<PathBuf, String>,
}

fn resolve() -> Result<Manifest, String> {
    let path = match env::var_os("Z_PLUGIN") {
        Some(path) => PathBuf::from(path),
        None => ["/usr/local/lib/dezorkify/z.so", "/usr/lib/dezorkify/z.so"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .ok_or("set Z_PLUGIN to the LLVM 22 plugin z.so")?,
    };
    let plugin = path
        .canonicalize()
        .map_err(|e| format!("cannot locate Z_PLUGIN {}: {e}", path.display()))?;
    let file = plugin.with_extension("json");
    let invalid = |why: &str| {
        format!(
            "irbridge manifest {}: {why}; rebuild with mlir/build.sh",
            file.display()
        )
    };
    let data = fs::read(&file).map_err(|e| invalid(&e.to_string()))?;
    let m: Manifest = serde_json::from_slice(&data).map_err(|e| invalid(&e.to_string()))?;
    if m.schema != 1
        || m.major != 22
        || !m.prefix.is_empty()
        || m.plugins[0] != plugin
        || !m.tools.get("mlir-opt").is_some_and(|p| p.is_absolute())
        || !m.mlir_args.iter().all(|arg| {
            arg.split_once('=')
                .is_some_and(|(_, path)| Path::new(path) == plugin)
        })
    {
        return Err(invalid("expected local LLVM 22 and the selected Z_PLUGIN"));
    }
    for path in [&m.tools["mlir-opt"], &plugin] {
        let bytes = fs::read(path).map_err(|e| invalid(&format!("{}: {e}", path.display())))?;
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if m.sha256.get(path) != Some(&digest) {
            return Err(invalid(&format!("{} has changed", path.display())));
        }
    }
    Ok(m)
}

/// A fresh optimizer command using the installation selected on first use.
pub fn mlir_opt() -> Result<Command, String> {
    static BRIDGE: LazyLock<Result<Manifest, String>> = LazyLock::new(resolve);
    let m = BRIDGE.as_ref().map_err(Clone::clone)?;
    let mut command = Command::new(&m.tools["mlir-opt"]);
    command.args(&m.mlir_args);
    Ok(command)
}
