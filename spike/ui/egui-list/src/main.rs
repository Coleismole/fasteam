#![windows_subsystem = "windows"]
use eframe::egui;
struct App { q: String }
impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.text_edit_singleline(&mut self.q);
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 24.0, 2000, |ui, r| for i in r { ui.label(format!("Example game number {i}")); });
    }
}
fn main() -> eframe::Result {
    let o = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 600.0]), ..Default::default() };
    eframe::run_native("ui bench: egui", o, Box::new(|_| Ok(Box::new(App { q: String::new() }))))
}
