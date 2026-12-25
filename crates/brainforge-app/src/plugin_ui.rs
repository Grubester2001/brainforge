//! Drawing the elements plugins return (headings, text, controls, note links) in the
//! app's own style.

use std::fmt::Debug;
use std::hash::Hash;

use brainforge_plugin::api::{Action, Element};
use egui::{RichText, TextEdit, Ui};

/// What the user did with a plugin's elements.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementResponse {
    /// A control changed; send it to the plugin.
    Action(Action),
    /// A note link was clicked: the vault path to open.
    Open(String),
}

/// Draw `elements` of the view `view`.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `view` - View id, passed back in actions (and part of the text fields' ids)
/// * `elements` - What the plugin returned
/// * `interactive` - False draws controls disabled (code blocks in notes)
///
/// # Returns
///
/// The control used or the link clicked this frame, if any
pub fn show_elements(
    ui: &mut Ui,
    view: &str,
    elements: &[Element],
    interactive: bool,
) -> Option<ElementResponse> {
    let mut response = None;
    let action = |element: &str, value: Option<String>| {
        Some(ElementResponse::Action(Action {
            view: view.to_owned(),
            element: element.to_owned(),
            value,
        }))
    };
    for element in elements {
        match element {
            Element::Heading(text) => {
                ui.strong(text);
            }
            Element::Text(text) => {
                ui.label(text);
            }
            Element::Note(text) => {
                ui.label(RichText::new(text).weak().small());
            }
            Element::Separator => {
                ui.separator();
            }
            Element::Button(button) => {
                if ui
                    .add_enabled(interactive, egui::Button::new(&button.label))
                    .clicked()
                {
                    response = action(&button.id, None);
                }
            }
            Element::Toggle(toggle) => {
                let mut value = toggle.value;
                if ui
                    .add_enabled(interactive, egui::Checkbox::new(&mut value, &toggle.label))
                    .changed()
                {
                    response = action(&toggle.id, Some(value.to_string()));
                }
            }
            Element::TextInput(input) => {
                if let Some(text) = text_input(ui, (view, &input.id), &input.label, &input.value)
                    .filter(|_| interactive)
                {
                    response = action(&input.id, Some(text));
                }
            }
            Element::NoteLink(link) => {
                if ui
                    .add_enabled(interactive, egui::Link::new(&link.label))
                    .clicked()
                {
                    response = Some(ElementResponse::Open(link.path.clone()));
                }
            }
        }
    }
    response
}

/// A labelled one-line field. What is typed stays local until the field is left.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `key` - Tells this field's draft apart from others in the same place
/// * `label` - Shown before the field
/// * `value` - The current value, shown while the field is not being edited
///
/// # Returns
///
/// The new text if the field was left with a changed value
pub fn text_input(ui: &mut Ui, key: impl Hash + Debug, label: &str, value: &str) -> Option<String> {
    let draft_id = ui.scope_id().with(("brainforge-text-input", key));
    // While the field has focus its text lives in egui's temporary data, so the
    // stored value does not overwrite what is being typed.
    let mut text = ui
        .data(|data| data.get_temp::<String>(draft_id))
        .unwrap_or_else(|| value.to_owned());
    let field = ui
        .horizontal(|ui| {
            let heading = ui.label(label);
            ui.add(TextEdit::singleline(&mut text).desired_width(f32::INFINITY))
                .labelled_by(heading.id)
        })
        .inner;
    if field.lost_focus() {
        ui.data_mut(|data| data.remove::<String>(draft_id));
        return (text != value).then_some(text);
    }
    if field.has_focus() {
        ui.data_mut(|data| data.insert_temp(draft_id, text));
    }
    None
}

#[cfg(test)]
mod tests {
    use brainforge_plugin::api::{Button, NoteLink, TextInput, Toggle};
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    fn elements() -> Vec<Element> {
        vec![
            Element::Heading("Title".into()),
            Element::Text("Body".into()),
            Element::Note("Small".into()),
            Element::Separator,
            Element::Button(Button {
                id: "go".into(),
                label: "Go".into(),
            }),
            Element::Toggle(Toggle {
                id: "flag".into(),
                label: "Flag".into(),
                value: false,
            }),
            Element::TextInput(TextInput {
                id: "name".into(),
                label: "Name".into(),
                value: "old".into(),
            }),
            Element::NoteLink(NoteLink {
                label: "Open it".into(),
                path: "Notes/A.md".into(),
            }),
        ]
    }

    fn harness(interactive: bool) -> Harness<'static, Vec<ElementResponse>> {
        Harness::new_ui_state(
            move |ui, responses: &mut Vec<ElementResponse>| {
                responses.extend(show_elements(ui, "view", &elements(), interactive));
            },
            Vec::new(),
        )
    }

    fn action(element: &str, value: Option<&str>) -> ElementResponse {
        ElementResponse::Action(Action {
            view: "view".into(),
            element: element.into(),
            value: value.map(str::to_owned),
        })
    }

    #[test]
    fn controls_and_links_report_what_was_used() {
        let mut harness = harness(true);
        harness.run();
        harness.get_by_label("Title");
        harness.get_by_label("Small");

        harness.get_by_label("Go").click();
        harness.run();
        harness.get_by_label("Flag").click();
        harness.run();
        harness.get_by_label("Open it").click();
        harness.run();
        let field = harness.get_by_role_and_label(Role::TextInput, "Name");
        field.focus();
        field.type_text("er");
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();

        assert_eq!(
            harness.state(),
            &[
                action("go", None),
                action("flag", Some("true")),
                ElementResponse::Open("Notes/A.md".into()),
                action("name", Some("older")),
            ]
        );
    }

    #[test]
    fn disabled_elements_report_nothing() {
        let mut harness = harness(false);
        harness.run();

        harness.get_by_label("Go").click();
        harness.get_by_label("Open it").click();
        harness.run();

        assert!(harness.state().is_empty());
    }
}
