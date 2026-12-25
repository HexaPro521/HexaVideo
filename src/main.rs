#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hexavideo::compose::gpu;
use hexavideo::export::{Format, Hw, Progress, Settings, export};
use hexavideo::{ffmpeg, model::Project, ui::App};
use std::path::PathBuf;

const USAGE: &str = "HexaVideo

  hexavideo [project.hexavideo]                 open the editor
  hexavideo export project.hexavideo out.mp4    render without a window
                                                (mp4, mov, webm, gif, wav, mp3, m4a)";

/// Show output in the terminal we were started from; GUI programs have none.
fn attach_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        // SAFETY: plain Win32 call; failing (no parent console) is harmless.
        unsafe { AttachConsole(u32::MAX) };
    }
}

fn cli(args: &[String]) -> anyhow::Result<()> {
    let [project, out] = args else { anyhow::bail!("{USAGE}") };
    anyhow::ensure!(ffmpeg::locate(), "ffmpeg was not found");
    let p = Project::load(project.as_ref())?;
    let path = PathBuf::from(out);
    let ext = path.extension().unwrap_or_default().to_string_lossy().into_owned();
    let format = Format::from_ext(&ext).ok_or_else(|| anyhow::anyhow!("Unknown output format .{ext}"))?;
    let s = Settings {
        path,
        format,
        hw: Hw::Software,
        width: p.width,
        height: p.height,
        quality: 65.0,
        audio_kbps: 192,
        range: p.range(),
    };
    let t = std::time::Instant::now();
    export(&p, &s, &Progress::default())?;
    println!("Wrote {out}: {} frames in {:.1} s", s.range.1 - s.range.0, t.elapsed().as_secs_f32());
    Ok(())
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("export") => {
            attach_console();
            if let Err(e) = cli(&args[1..]) {
                eprintln!("{e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
        Some("--help" | "-h" | "/?") => {
            attach_console();
            println!("{USAGE}");
            return Ok(());
        }
        _ => {}
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HexaVideo")
            .with_app_id("hexavideo")
            .with_icon(hexa_ui::window_icon(&hexa_ui::VIDEO))
            .with_inner_size([1500.0, 920.0])
            .with_min_inner_size([960.0, 600.0])
            .with_maximized(true)
            .with_drag_and_drop(true),
        wgpu_options: gpu::window_setup(),
        ..Default::default()
    };
    let open = args.first().map(PathBuf::from);
    eframe::run_native(
        "HexaVideo",
        options,
        Box::new(|cc| {
            if let Some(w) = &cc.wgpu_render_state {
                gpu::share(w);
            }
            let mut app = App::new(&cc.egui_ctx, open);
            app.window = cc.wgpu_render_state.clone();
            app.enable_autosave();
            Ok(Box::new(app))
        }),
    )
}
