#![windows_subsystem = "windows"]
slint::slint! {
    import { ListView, LineEdit } from "std-widgets.slint";
    export component Main inherits Window {
        in property <[string]> games;
        title: "ui bench: slint";
        preferred-width: 900px; preferred-height: 600px;
        VerticalLayout {
            LineEdit { placeholder-text: "Search"; }
            ListView { for g in root.games: HorizontalLayout { padding: 4px; spacing: 8px; Rectangle { width: 24px; background: #3a6; } Text { text: g; } } }
        }
    }
}
fn main() {
    let ui = Main::new().unwrap();
    let rows: Vec<slint::SharedString> = (0..2000).map(|i| format!("Example game number {i}").into()).collect();
    ui.set_games(std::rc::Rc::new(slint::VecModel::from(rows)).into());
    ui.run().unwrap();
}
