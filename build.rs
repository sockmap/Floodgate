use std::{
    env,
    error::Error,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let dashboard = root.join("dashboard");
    let built = dashboard.join("dist");
    println!("cargo::rerun-if-changed=build.rs");

    let mut files = Vec::new();
    if built.is_dir() {
        println!("cargo::rerun-if-changed={}", built.display());
        collect(&built, &mut files)?;
        files.sort();
    } else {
        println!("cargo::rerun-if-changed={}", dashboard.display());
    }

    let mut code = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for file in &files {
        let relative = file
            .strip_prefix(&built)?
            .to_string_lossy()
            .replace('\\', "/");
        let source = file.to_string_lossy().into_owned();
        writeln!(
            code,
            "({:?}, include_bytes!({source:?})),",
            format!("/{relative}")
        )?;
    }
    code.push_str("];\n");
    fs::write(Path::new(&env::var("OUT_DIR")?).join("assets.rs"), code)?;
    Ok(())
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}
