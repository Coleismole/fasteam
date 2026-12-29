#![windows_subsystem = "windows"]
use iced::widget::{column, scrollable, text, text_input};
#[derive(Default)]
struct App { q: String }
#[derive(Clone, Debug)]
enum Msg { Q(String) }
fn update(a: &mut App, m: Msg) { let Msg::Q(q) = m; a.q = q; }
fn view(a: &App) -> iced::Element<'_, Msg> {
    // iced 0.14 has no virtualised list widget, so all 2000 rows are laid out.
    let rows = column((0..2000).map(|i| text(format!("Example game number {i}")).into())).spacing(8);
    column![text_input("Search", &a.q).on_input(Msg::Q), scrollable(rows).width(iced::Fill).height(iced::Fill)].into()
}
fn main() -> iced::Result { iced::application(App::default, update, view).title("ui bench: iced").window_size((900.0, 600.0)).run() }
