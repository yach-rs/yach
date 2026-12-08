use std::env;

use vergen_gitcl::{Emitter, Gitcl};

fn main() {
    if matches!(env::var("TARGET").as_deref(), Ok("aarch64-apple-darwin")) {
        // Keep ctor's startup code in __text so ld can insert ARM64 branch islands.
        println!("cargo::rustc-link-arg-bin=yach=-Wl,-rename_section,__TEXT,__text_startup,__TEXT,__text");
    }

    if matches!(env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("ios")) {
        // Xcode builds the Swift bridge framework first and embeds it beside the executable.
        println!("cargo::rerun-if-env-changed=BUILT_PRODUCTS_DIR");
        if let Ok(products) = env::var("BUILT_PRODUCTS_DIR") {
            println!("cargo::rustc-link-search=framework={products}");
        }
        println!("cargo::rustc-link-arg-bin=yach=-Wl,-rpath,@executable_path/Frameworks");
    }

    let git = Gitcl::builder()
        .sha(true)
        .describe(true, true, None)
        .build();
    Emitter::default()
        .add_instructions(&git)
        .expect("Git metadata instructions must be valid")
        .emit()
        .expect("Git metadata must be emitted");
}
