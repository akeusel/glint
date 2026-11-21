fn main() {
    // The UI draws its own controls with a fixed dark palette; the stock style
    // only provides the scroll bars, so pin it to dark as well.
    // Texts are English in the .slint file; other languages are compiled in
    // from translations/<lang>/LC_MESSAGES/glint.po (no context: one msgid,
    // one translation, unless the .slint file names a context).
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/settings.slint", config).expect("failed to compile the settings UI");

    glint_build::Resources { description: "Glint RGB lighting", file_name: "glint.exe" }.embed();
}
