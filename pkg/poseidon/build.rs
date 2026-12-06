use std::env;

use vergen_gitcl::{Emitter, Gitcl};

fn main() {
    if matches!(env::var("TARGET").as_deref(), Ok("aarch64-apple-darwin")) {
        // Keep ctor's startup code in __text so ld can insert ARM64 branch islands.
        println!(
            "cargo::rustc-link-arg-bin=yach=-Wl,-rename_section,__TEXT,__text_startup,__TEXT,__text"
        );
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
