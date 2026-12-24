use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut fixture, mut screenshot) = (String::from("list"), None::<PathBuf>);
    let mut scale = 1.0f32;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => fixture = args.next().ok_or_else(|| anyhow::anyhow!("--fixture needs a name"))?,
            "--screenshot" => {
                screenshot = Some(args.next().ok_or_else(|| anyhow::anyhow!("--screenshot needs a path"))?.into())
            }
            "--scale" => scale = args.next().ok_or_else(|| anyhow::anyhow!("--scale needs a value"))?.parse()?,
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    app_builder::fixtures::set_scale(scale);
    app_builder::fixtures::run(&fixture, screenshot.as_deref())
}
