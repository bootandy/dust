use clap::CommandFactory;
use clap_complete::{generate_to, shells::*};
use clap_mangen::Man;
use std::fs::File;
use std::io::Error;
use std::path::{Path, PathBuf};

include!("src/cli.rs");

fn main() -> Result<(), Error> {
    // `shared_extents`: --shared-blocks counts physical extents in a byte-range
    // map instead of APFS clone ids. Linux has no clone ids, so it always does.
    println!("cargo::rustc-check-cfg=cfg(shared_extents)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        || std::env::var_os("CARGO_FEATURE_EXACT_SHARED_BLOCKS").is_some()
    {
        println!("cargo::rustc-cfg=shared_extents");
    }

    let generated_root = std::env::var_os("DUST_GENERATED_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"))
                .join("generated")
        });
    println!("cargo:rerun-if-env-changed=DUST_GENERATED_DIR");
    let completions_dir = generated_root.join("completions");
    let man_dir = generated_root.join("man-page");
    std::fs::create_dir_all(&completions_dir)?;
    std::fs::create_dir_all(&man_dir)?;

    let app_name = "dust";
    let mut cmd = Cli::command();

    generate_to(Bash, &mut cmd, app_name, &completions_dir)?;
    generate_to(Zsh, &mut cmd, app_name, &completions_dir)?;
    generate_to(Fish, &mut cmd, app_name, &completions_dir)?;
    generate_to(PowerShell, &mut cmd, app_name, &completions_dir)?;
    generate_to(Elvish, &mut cmd, app_name, &completions_dir)?;

    let file = man_dir.join("dust.1");
    let mut file = File::create(file)?;

    Man::new(cmd).render(&mut file)?;

    Ok(())
}
