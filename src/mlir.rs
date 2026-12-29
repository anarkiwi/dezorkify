//! Run the recovery pipeline with a private working directory per story.
use crate::{Disassembly, Facts, Story};
use std::{
    env,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn plugin() -> Result<PathBuf, String> {
    let path = match env::var_os("Z_PLUGIN") {
        Some(path) => PathBuf::from(path),
        None => ["/usr/local/lib/dezorkify/z.so", "/usr/lib/dezorkify/z.so"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .ok_or("set Z_PLUGIN to the LLVM 22 recovery plugin z.so")?,
    };
    path.canonicalize()
        .map_err(|e| format!("cannot locate Z_PLUGIN {}: {e}", path.display()))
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
    let plugin = plugin()?;
    let mut command = Command::new("mlir-opt");
    if timing.is_some() {
        command.args(["--mlir-timing", "--mlir-output-format=json"]);
    }
    if let Some(path) = output {
        command.arg("--mlir-print-debuginfo").arg("-o").arg(path);
    }

    let result = command
        .current_dir(dir)
        .arg("--load-dialect-plugin")
        .arg(&plugin)
        .arg("--load-pass-plugin")
        .arg(&plugin)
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
            plugin.display(),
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
