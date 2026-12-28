//! ZAPF reports overflowing 14-bit branches by source line, including
//! duplicates from its layout passes. Keep the direct build untouched.
use super::Result;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

pub(super) fn overflows(log: &str) -> BTreeSet<usize> {
    log.lines()
        .filter_map(|line| {
            let (_, end) = line.rsplit_once("recovered.zap:")?;
            end.strip_suffix(": error: branch target is too far away")?
                .parse()
                .ok()
        })
        .collect()
}

// A short branch of the opposite polarity skips a 16-bit unconditional
// jump. The original instruction, including any store, runs exactly once.
fn expand(source: &str, sites: &BTreeSet<usize>, count: &mut usize) -> Option<String> {
    let mut output = String::with_capacity(source.len());
    let before = *count;
    for (i, line) in source.lines().enumerate() {
        if sites.contains(&(i + 1)) {
            let (body, branch) = line.rsplit_once(' ')?;
            let (polarity, label) = branch.split_at_checked(1)?;
            let reverse = match polarity {
                "/" => "\\",
                "\\" => "/",
                _ => return None,
            };
            if label.strip_prefix("?L")?.parse::<usize>().is_err() {
                return None;
            }
            *count += 1;
            output.push_str(&format!(
                "{body} {reverse}?RELAX{count}\n\tJUMP {label}\n?RELAX{count}:"
            ));
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    (*count - before == sites.len()).then_some(output)
}

pub(super) fn assemble(dir: &Path, release: u16, serial: &str) -> Result<usize> {
    let original = dir.with_file_name("recovered");
    let mut log = fs::read_to_string(original.join("build.log"))?;
    let mut code = fs::read_to_string(original.join("recovered.zap"))?;
    for path in super::files(&original)? {
        if path.extension().is_some_and(|s| s == "zap") && !path.ends_with("recovered.zap") {
            fs::copy(&path, dir.join(path.file_name().unwrap()))?;
        }
    }
    let mut count = 0;
    loop {
        // Each expansion consumes an original ?L target. The new labels
        // cannot be expanded again, even when another branch gets longer.
        let sites = overflows(&log);
        if sites.is_empty() {
            return Ok(0);
        }
        let Some(expanded) = expand(&code, &sites, &mut count) else {
            return Ok(0);
        };
        code = expanded;
        fs::write(dir.join("recovered.zap"), &code)?;
        let file = fs::File::create(dir.join("build.log"))?;
        let status = Command::new("timeout")
            .args([
                "-k",
                "10",
                "300",
                "zapf",
                "-r",
                &release.to_string(),
                "-s",
                serial,
                "recovered.zap",
            ])
            .current_dir(dir)
            .stderr(file.try_clone()?)
            .stdout(file)
            .status()?;
        if status.success() {
            return Ok(count);
        }
        log = fs::read_to_string(dir.join("build.log"))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_branch_and_backward_edge() {
        let sites = overflows(
            "Measuringrecovered.zap:1: error: branch target is too far away\n\
             recovered.zap:1: error: branch target is too far away\n\
             recovered.zap:3: error: branch target is too far away\n\
             recovered_data.zap:2: error: branch target is too far away\n",
        );
        assert_eq!(sites, BTreeSet::from([1, 3]));
        let mut count = 0;
        let code = expand(
            "?L1: FIRST? X >Y /?L7\n\tCRLF\n\tZERO? Y \\?L1\n",
            &sites,
            &mut count,
        )
        .unwrap();
        assert_eq!(
            code,
            "?L1: FIRST? X >Y \\?RELAX1\n\tJUMP ?L7\n?RELAX1:\n\tCRLF\n\tZERO? Y /?RELAX2\n\tJUMP ?L1\n?RELAX2:\n"
        );
        assert!(expand(&code, &sites, &mut count).is_none());
        assert!(expand("JUMP ?L7", &BTreeSet::from([1]), &mut count).is_none());
    }
}
