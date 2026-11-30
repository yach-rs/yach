use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_files(directory: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={}", directory.display());
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, files)?;
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            files.push(path);
        }
    }
    Ok(())
}

fn line_content(line: &str) -> &str {
    line.strip_suffix('\n')
        .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line))
}

fn body(text: &str) -> &str {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return text;
    };
    if line_content(first) != "---" {
        return text;
    }
    let mut offset = first.len();
    for line in lines {
        offset += line.len();
        if line_content(line) == "---" {
            return &text[offset..];
        }
    }
    text
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest directory")?);
    let docs = manifest.join("../../docs").canonicalize()?;
    let corpus = docs.join("engineering");
    let mut files = Vec::new();
    collect_files(&corpus, &mut files)?;
    files.sort();
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);

    let mut generated = String::from("static INVENTORY: &[Entry] = &[\n");
    for path in files {
        let name = path
            .strip_prefix(&docs)?
            .components()
            .map(|component| {
                component
                    .as_os_str()
                    .to_str()
                    .ok_or("non-UTF-8 documentation path")
            })
            .collect::<Result<Vec<_>, _>>()?
            .join("/");
        let uri = ["yach-docs://", &name].concat();
        let contents = fs::read_to_string(&path)?;
        let output = out.join(&name);
        fs::create_dir_all(output.parent().ok_or("missing output parent")?)?;
        fs::write(&output, body(&contents))?;
        let absolute = output.to_str().ok_or("non-UTF-8 documentation path")?;
        writeln!(
            generated,
            "    Entry {{ uri: {uri:?}, name: {name:?}, text: include_str!({absolute:?}) }},"
        )?;
    }
    generated.push_str("];\n");
    fs::write(out.join("embedded_docs.rs"), generated)?;
    Ok(())
}
