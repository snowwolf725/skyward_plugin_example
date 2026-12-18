//! Build a Skyward plug-in install package from this example.
//!
//! The result is a zip containing everything under `resources/` at its root
//! (so `plugin.json` sits next to the library) and the compiled Android
//! library renamed to the `payload` named in the manifest: `runtime.so`.
//!
//!   cargo run --bin pack --features pack
//!   cargo run --bin pack --features pack -- --out /tmp/my-plugin.aerap

use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const DEFAULT_SO: &str = "target/aarch64-linux-android/release/libskyward_plugin_image_browser.so";
const PAYLOAD: &str = "runtime.so";

fn main() {
    if let Err(err) = run() {
        eprintln!("pack: {err}");
        std::process::exit(1);
    }
}

fn usage() {
    println!(
        "usage: cargo run --bin pack --features pack -- [options]\n\
         \n\
         options:\n\
           --so <path>         compiled library (default: {DEFAULT_SO})\n\
           --resources <dir>   manifest and resources (default: resources)\n\
           --out <zip>         package to write (default: target/plugin/<name>-<version>.zip)\n\
           -h, --help          show this help"
    );
}

/// Paths may be given relative to the shell's directory or the project root.
fn resolve(root: &Path, given: PathBuf) -> PathBuf {
    if given.is_absolute() || given.exists() {
        given
    } else {
        root.join(given)
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut so = PathBuf::from(DEFAULT_SO);
    let mut resources = PathBuf::from("resources");
    let mut out = PathBuf::from(format!(
        "target/plugin/{}-{}.zip",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    ));

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--so" => so = args.next().ok_or("--so needs a path")?.into(),
            "--resources" => resources = args.next().ok_or("--resources needs a directory")?.into(),
            "--out" => out = args.next().ok_or("--out needs a path")?.into(),
            "-h" | "--help" => {
                usage();
                return Ok(());
            }
            other => return Err(format!("unknown option `{other}` (try --help)").into()),
        }
    }

    let resources = resolve(&root, resources);
    let so = resolve(&root, so);
    let out = resolve(&root, out);

    if !resources.is_dir() {
        return Err(format!("resources directory not found: {}", resources.display()).into());
    }
    if !resources.join("plugin.json").is_file() {
        return Err(format!("missing manifest: {}", resources.join("plugin.json").display()).into());
    }
    if !so.is_file() {
        return Err(format!(
            "compiled library not found: {} (build it with build.sh first)",
            so.display()
        )
        .into());
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }

    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut zip = ZipWriter::new(File::create(&out)?);
    let mut count = 0;

    for (name, path) in resource_files(&resources)? {
        // The compiled payload always wins over a stale copy in resources.
        if name == PAYLOAD {
            println!("pack: ignoring resources/{name}; using the compiled {PAYLOAD}");
            continue;
        }
        zip.start_file(&name, options)?;
        zip.write_all(&fs::read(&path)?)?;
        count += 1;
    }

    zip.start_file(PAYLOAD, options)?;
    zip.write_all(&fs::read(&so)?)?;
    count += 1;
    zip.finish()?;

    println!(
        "pack: wrote {} ({} files, {} bytes)",
        out.display(),
        count,
        fs::metadata(&out)?.len()
    );
    Ok(())
}

/// Every file below `dir`, with its path relative to `dir`, sorted by name.
fn resource_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, Box<dyn Error>> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let mut entries = fs::read_dir(&folder)?
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let relative = path
                    .strip_prefix(dir)?
                    .to_string_lossy()
                    .replace('\\', "/");
                found.push((relative, path));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}
