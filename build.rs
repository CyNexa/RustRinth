fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=Cargo.toml");
        println!("cargo:rerun-if-changed=assets/rustrinth.rc");
        println!("cargo:rerun-if-changed=assets/rustrinth.ico");

        let out_dir = match std::env::var_os("OUT_DIR") {
            Some(dir) => std::path::PathBuf::from(dir),
            None => return,
        };
        let res_path = out_dir.join("rustrinth.res");
        let version = env!("CARGO_PKG_VERSION");
        let template = std::fs::read_to_string("assets/rustrinth.rc").unwrap();
        let rc = out_dir.join("rustrinth.rc");
        std::fs::write(
            &rc,
            template
                .replace("@VERSION@", version)
                .replace("@VERSION_NUM@", &version.replace('.', ",")),
        )
        .unwrap();
        let rc_status = std::process::Command::new("rc.exe")
            .current_dir("assets")
            .args([
                "/nologo",
                "/fo",
                &res_path.to_string_lossy(),
                &rc.to_string_lossy(),
            ])
            .status();

        match rc_status {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
            Ok(status) => {
                println!("cargo:warning=rc.exe exited with status {status}; exe icon not embedded");
            }
            Err(err) => {
                println!("cargo:warning=rc.exe unavailable ({err}); exe icon not embedded");
            }
        }
    }
}
