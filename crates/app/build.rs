fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    if let Err(err) = slint_build::compile_with_config("ui", config) {
        panic!("failed to compile the user interface: {err}");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icon/e-reader.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon/e-reader.ico");
        if let Err(err) = resource.compile() {
            panic!("failed to embed the Windows icon: {err}");
        }
    }
}
