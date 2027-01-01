//! Run the recovery pipeline with a private working directory per story.
use crate::{Disassembly, Facts, Story};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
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
            .ok_or("set Z_PLUGIN to the LLVM 22 recovery plugin z.so")?,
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

pub(crate) fn recover(story: &Story, found: &Disassembly) -> Result<Facts, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("cannot create MLIR workspace: {e}"))?;
    lift(story, found, dir.path())?;
    analyze(story, dir.path(), false)
}

pub(crate) fn lift(story: &Story, found: &Disassembly, dir: &Path) -> Result<(), String> {
    let input = dir.join("story.mlir");
    File::create(&input)
        .and_then(|file| {
            let mut out = BufWriter::new(file);
            crate::pcode::module(story, found, &mut out, true)?;
            out.flush()
        })
        .map_err(|e| format!("cannot write p-code: {e}"))
}

pub(crate) fn optimize(
    dir: &Path,
    passes: &str,
    output: Option<&Path>,
    timing: Option<&str>,
) -> Result<(), String> {
    let mut command = mlir_opt()?;
    if timing.is_some() {
        command.args(["--mlir-timing", "--mlir-output-format=json"]);
    }
    if let Some(path) = output {
        command.arg("--mlir-print-debuginfo").arg("-o").arg(path);
    }

    let result = command
        .current_dir(dir)
        .args([
            "--mlir-disable-threading",
            "--mlir-print-op-on-diagnostic=false",
        ])
        .arg(format!("--pass-pipeline=builtin.module({passes})"))
        .arg("story.mlir")
        .stdout(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run LLVM 22 mlir-opt: {e}"))?;
    if !result.status.success() {
        let message = String::from_utf8_lossy(&result.stderr[..result.stderr.len().min(4096)]);
        return Err(format!(
            "mlir-opt z-recover failed ({}) with {}: {}",
            result.status,
            Path::new(command.get_program()).display(),
            message.trim()
        ));
    }
    if let Some(file) = timing {
        fs::write(dir.join(file), result.stderr).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) const RECOVERY: &str = "z-recover{facts=facts.json globals=false basis=true}";

pub(crate) fn analyze(story: &Story, dir: &Path, profile: bool) -> Result<Facts, String> {
    optimize(dir, RECOVERY, None, profile.then_some("solve.json"))?;
    let bytes = fs::read(dir.join("facts.json"))
        .map_err(|e| format!("cannot read z-recover output: {e}"))?;
    let facts = Facts::read(&bytes, story).map_err(|e| format!("invalid z-recover output: {e}"))?;
    if facts.about.version < [1, 4] || !facts.about.options.basis || facts.about.options.globals {
        return Err("z-recover did not return role facts with a basis".into());
    }
    Ok(facts)
}
