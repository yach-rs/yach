use vergen_gitcl::{Emitter, Gitcl};

fn main() {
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
