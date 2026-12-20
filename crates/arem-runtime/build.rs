fn main() {
    println!("cargo::rerun-if-changed=arem.rc");
    println!("cargo::rerun-if-changed=../../assets/arem-app.ico");
    embed_resource::compile("arem.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed the Arem application icon");
}
