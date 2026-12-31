use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=OHP_DISTRIBUTION");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("distribution.json");
    if let Some(name) = env::var_os("OHP_DISTRIBUTION") {
        let path = PathBuf::from(name)
            .canonicalize()
            .expect("OHP_DISTRIBUTION");
        println!("cargo:rerun-if-changed={}", path.display());
        fs::copy(path, out).unwrap();
    } else {
        fs::write(out, "{}").unwrap();
    }
}
