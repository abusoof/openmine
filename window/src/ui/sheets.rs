//! The dialogs over the page: opening and closing them, and the two that ask something.

use super::tasks::{Answer, later};
use super::{Ui, on, view};
use slint::ComponentHandle;

/// The question that is open, and who waits for its answer. Dropped, the answer is no.
pub enum Question {
    Yes(Answer<()>),
    Text(Answer<String>),
}

/// A question to answer with yes or no.
pub struct Confirm<'a> {
    pub heading: &'a str,
    pub text: &'a str,
    pub ok: &'a str,
    pub cancel: &'a str,
    /// Yes takes something away.
    pub danger: bool,
}

impl Default for Confirm<'_> {
    fn default() -> Self {
        Confirm { heading: "", text: "", ok: "OK", cancel: "Cancel", danger: false }
    }
}

impl Ui {
    pub fn connect_sheets(&self) {
        let ui = self;
        let confirm = ui.window.global::<view::Confirm>();
        on!(ui, confirm.on_yes() => {
            let question = ui.question.take();
            ui.close_sheet();
            if let Some(Question::Yes(answer)) = question {
                answer.give(());
            }
        });
        let ask = ui.window.global::<view::Ask>();
        on!(ui, ask.on_done(value) => {
            let question = ui.question.take();
            ui.close_sheet();
            if let Some(Question::Text(answer)) = question
                && !value.trim().is_empty()
            {
                answer.give(value.trim().to_string());
            }
        });
    }

    /// Opens a dialog. What another one asked stays without an answer.
    pub fn open_sheet(&self, sheet: view::Sheet) {
        self.browser_closed();
        self.question.take();
        self.window.global::<view::App>().set_sheet(sheet);
    }

    pub fn close_sheet(&self) {
        self.open_sheet(view::Sheet::None);
    }

    /// Closes this dialog, unless another one took its place.
    pub fn close_if(&self, sheet: view::Sheet) {
        if self.window.global::<view::App>().get_sheet() == sheet {
            self.close_sheet();
        }
    }

    /// Asks and waits. True only for the yes button.
    pub async fn confirm(&self, question: Confirm<'_>) -> bool {
        let (answer, answered) = later();
        self.open_sheet(view::Sheet::Confirm);
        let sheet = self.window.global::<view::Confirm>();
        sheet.set_heading(question.heading.into());
        sheet.set_text(question.text.into());
        sheet.set_ok(question.ok.into());
        sheet.set_cancel(question.cancel.into());
        sheet.set_danger(question.danger);
        *self.question.borrow_mut() = Some(Question::Yes(answer));
        answered.await.is_some()
    }

    /// Asks for one line of text and waits. `None` when it was left or stayed empty.
    pub async fn ask_text(&self, heading: &str, note: &str, label: &str, value: &str, ok: &str) -> Option<String> {
        let (answer, answered) = later();
        self.open_sheet(view::Sheet::Ask);
        let sheet = self.window.global::<view::Ask>();
        sheet.set_heading(heading.into());
        sheet.set_note(note.into());
        sheet.set_label(label.into());
        sheet.set_value(value.into());
        sheet.set_ok(ok.into());
        *self.question.borrow_mut() = Some(Question::Text(answer));
        answered.await
    }
}
