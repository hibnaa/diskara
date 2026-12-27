//! Diskara: file search, content search and disk usage analysis.
#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod content;
mod disk;
mod files;
mod lang;
mod look;
mod page;
mod prefs;
mod settings;
mod shared;

use page::Page;
use std::path::PathBuf;

struct Arguments {
    data: Option<PathBuf>,
    gpu: Option<bool>,
    start: Option<(Page, PathBuf)>,
}
/// `diskara [--cpu | --gpu] [--data DIR] [--files | --content | --analyze] [FOLDER]`
fn arguments(args: impl Iterator<Item = String>) -> Arguments {
    let mut out = Arguments {
        data: None,
        gpu: None,
        start: None,
    };
    let mut page = Page::Files;
    let mut args = args;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--cpu" => out.gpu = Some(false),
            "--gpu" => out.gpu = Some(true),
            "--data" => out.data = args.next().map(PathBuf::from),
            "--files" => page = Page::Files,
            "--content" => page = Page::Content,
            "--analyze" => page = Page::Disk,
            folder => out.start = Some((page, PathBuf::from(folder))),
        }
    }
    if let Some((_, folder)) = &mut out.start
        && let Ok(full) = std::path::absolute(&*folder)
    {
        *folder = full;
    }
    out
}

/// The setting uses the GPU only while there is much to draw, so that an idle
/// window needs no graphics memory. `--gpu` always uses it if there is one.
fn renderer(argument: Option<bool>, setting: bool) -> nativyra::Renderer {
    use nativyra::Renderer::*;
    match (argument, setting) {
        (Some(true), _) => Auto,
        (None, true) => Adaptive,
        _ => Cpu,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    {
        use diskara_platform::elevate;
        // The administrator helper only reads the file table and exits.
        if args.first().is_some_and(|a| a == elevate::HELPER) {
            return Ok(elevate::helper(&args[1..])?);
        }
    }
    if args.iter().any(|a| a == "--version") {
        println!("diskara {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let args = arguments(args.into_iter());
    let directory = args
        .data
        .or_else(diskara_platform::data_dir)
        .ok_or("no directory for application data")?;
    let settings = settings::Settings::load(&directory);
    let options = nativyra::WindowOptions {
        title: "Diskara".into(),
        size: settings.size,
        minimum: (760, 480),
        renderer: renderer(args.gpu, settings.gpu),
        font: cfg!(windows).then(|| "Segoe UI".into()),
        icon: Some((look::app_icon(48), 48, 48)),
        ..Default::default()
    };
    let mut ui = nativyra::Ui::default();
    let app = app::App::new(&mut ui, settings, directory, args.start);
    nativyra::run(options, ui, app)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_line() {
        let parse = |s: &str| arguments(s.split(' ').map(str::to_owned));
        let a = parse("--gpu --data d --analyze x");
        assert_eq!(a.gpu, Some(true));
        assert_eq!(a.data, Some(PathBuf::from("d")));
        let (page, folder) = a.start.unwrap();
        assert!(page == Page::Disk && folder.is_absolute() && folder.ends_with("x"));
        assert!(parse("--cpu").start.is_none());
        use nativyra::Renderer;
        assert_eq!(renderer(a.gpu, false), Renderer::Auto);
        assert_eq!(renderer(Some(false), true), Renderer::Cpu);
        assert_eq!(renderer(None, true), Renderer::Adaptive);
        assert_eq!(renderer(None, false), Renderer::Cpu);
    }
}
