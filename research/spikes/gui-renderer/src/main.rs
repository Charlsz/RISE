// Spike: smallest realistic RISE window. Draws a 20k-point chamber-pressure-like curve.
use eframe::egui;

struct App { pts: Vec<egui::Pos2>, frames: u64 }

impl App {
    fn new() -> Self {
        // 20_000 samples = 10 s burn at dt = 0.5 ms, same as pressure_fed_test.yaml
        let n = 20_000;
        let pts = (0..n).map(|i| {
            let t = i as f32 / n as f32;
            let p = 1.0 - (-6.0 * t).exp();
            egui::pos2(t, p)
        }).collect();
        Self { pts, frames: 0 }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _f: &mut eframe::Frame) {
        self.frames += 1;
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.heading("RISE spike - chamber pressure");
            ui.label(format!("frames drawn: {}", self.frames));
            let (resp, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::hover());
            let r = resp.rect;
            let line: Vec<egui::Pos2> = self.pts.iter()
                .map(|p| egui::pos2(r.left() + p.x * r.width(), r.bottom() - p.y * r.height()))
                .collect();
            painter.add(egui::Shape::line(line, egui::Stroke::new(1.5, egui::Color32::LIGHT_BLUE)));
        });
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(feature = "glow")]
    let renderer = eframe::Renderer::Glow;
    #[cfg(all(feature = "wgpu", not(feature = "glow")))]
    let renderer = eframe::Renderer::Wgpu;
    let opts = eframe::NativeOptions {
        renderer,
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("rise-spike", opts, Box::new(|_cc| Ok(Box::new(App::new()))))
}
