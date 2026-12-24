/// A validated `%.2f`-style slider format.
pub(crate) fn fmt(format: &str) -> dear_app::imgui::NumericFormat<'_, f32> {
    dear_app::imgui::NumericFormat::<f32>::new(format).expect("valid format")
}
