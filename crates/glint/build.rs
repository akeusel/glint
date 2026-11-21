fn main() {
    // The UI draws its own controls with a fixed dark palette; the stock style
    // only provides the scroll bars, so pin it to dark as well.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/settings.slint", config).expect("failed to compile the settings UI");

    glint_build::Resources { description: "Glint – éclairage RGB", file_name: "glint.exe" }.embed();
}
