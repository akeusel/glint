fn main() {
    // "fluent" follows the Windows light/dark theme and accent color.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/settings.slint", config).expect("failed to compile the settings UI");
}
