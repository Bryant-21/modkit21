use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut fixture, mut screenshot) = (String::from("list"), None::<PathBuf>);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => fixture = args.next().ok_or_else(|| anyhow::anyhow!("--fixture needs a name"))?,
            "--screenshot" => {
                screenshot = Some(args.next().ok_or_else(|| anyhow::anyhow!("--screenshot needs a path"))?.into())
            }
            "--scale" => {
                let scale = args.next().ok_or_else(|| anyhow::anyhow!("--scale needs a number"))?;
                app_esp_editor::fixtures::set_scale(scale.parse()?);
            }
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    app_esp_editor::fixtures::run(&fixture, screenshot.as_deref())
}
