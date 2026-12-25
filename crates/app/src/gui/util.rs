//! Small helpers for moving data into Slint models.

use slint::{ModelRc, SharedString, VecModel};

use crate::{CategoryCard, PreviewRow, PreviewSection};
use ngplus_core::job::{ItemKind, Preview};

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Puts `items` into the model `current` without replacing it when the
/// number of rows is the same: only rows that changed get new data. A new
/// model would make Slint rebuild every row, and a scrolled list (or the
/// page around it) jumps back to the top when you tick one box. Calls `set`
/// with a new model only when the row count changed.
pub fn sync_model<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    items: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    use slint::Model;
    if let Some(rows) = current.as_any().downcast_ref::<VecModel<T>>()
        && rows.row_count() == items.len()
    {
        for (i, item) in items.into_iter().enumerate() {
            if rows.row_data(i).as_ref() != Some(&item) {
                rows.set_row_data(i, item);
            }
        }
        return;
    }
    set(model(items));
}

pub fn strings<I, S>(items: I) -> ModelRc<SharedString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    model(
        items
            .into_iter()
            .map(|s| SharedString::from(s.as_ref()))
            .collect(),
    )
}

pub fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Add => "add",
        ItemKind::Change => "change",
        ItemKind::Remove => "remove",
        ItemKind::Info => "info",
        ItemKind::Warning => "warning",
        ItemKind::Manual => "manual",
    }
}

/// A preview section for the UI. `result` is the step's preview or the
/// error that stopped it.
pub fn section(title: &str, result: &Result<Preview, String>) -> PreviewSection {
    match result {
        Ok(preview) => PreviewSection {
            title: title.into(),
            summary: preview.summary.as_str().into(),
            rows: model(
                preview
                    .items
                    .iter()
                    .map(|i| PreviewRow {
                        label: i.label.as_str().into(),
                        detail: soft_breaks(&i.detail).into(),
                        kind: kind_name(i.kind).into(),
                        admin: i.needs_admin,
                    })
                    .collect(),
            ),
            error: SharedString::new(),
        },
        Err(e) => PreviewSection {
            title: title.into(),
            summary: SharedString::new(),
            rows: model(Vec::new()),
            error: e.as_str().into(),
        },
    }
}

/// A category card with only the basics filled in.
pub fn card(key: &str, title: &str, available: bool, checked: bool) -> CategoryCard {
    CategoryCard {
        key: key.into(),
        title: title.into(),
        available,
        checked,
        busy: false,
        count: SharedString::new(),
        chips: strings(Vec::<String>::new()),
        more: SharedString::new(),
        note: if available {
            SharedString::new()
        } else {
            "Coming in a later update".into()
        },
        warn: SharedString::new(),
        error: SharedString::new(),
        can_open: false,
        open: false,
    }
}

/// First few names as chips plus "+N more".
pub fn chips(names: &[String], max: usize) -> (ModelRc<SharedString>, SharedString) {
    let count = fit_chips(names, max, CHIP_BUDGET);
    let more = if names.len() > count {
        format!("+{}", names.len() - count).into()
    } else {
        SharedString::new()
    };
    (strings(names.iter().take(count)), more)
}

/// Roughly how many characters of chips fit on one line of a half-width card.
const CHIP_BUDGET: usize = 34;

/// How many names fit in `budget` characters (each chip costs a few extra
/// for its padding), always at least one.
fn fit_chips(names: &[String], max: usize, budget: usize) -> usize {
    let mut used = 0;
    let mut count = 0;
    for name in names.iter().take(max) {
        used += name.chars().count() + 4;
        if count > 0 && used > budget {
            break;
        }
        count += 1;
    }
    count
}

/// Lets long names wrap (registry values such as
/// `DisableTailoredExperiencesWithDiagnosticData`, paths and package names):
/// in a word longer than 16 letters an invisible break point goes before each
/// capital, after `_`, `.`, `\` and `/`, and after 24 letters without one.
/// Without it such a word sets how narrow a column can get.
pub fn soft_breaks(text: &str) -> String {
    const ZWSP: char = '\u{200B}';
    let mut out = String::with_capacity(text.len() + 8);
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if word.chars().count() <= 16 {
            out.push_str(word);
            continue;
        }
        let mut prev = ' ';
        let mut run = 0;
        for c in word.chars() {
            let part_ends = matches!(prev, '_' | '.' | '\\' | '/') && c.is_alphanumeric();
            if run > 0 && ((c.is_uppercase() && prev.is_lowercase()) || part_ends || run >= 24) {
                out.push(ZWSP);
                run = 0;
            }
            prev = c;
            run += 1;
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_get_break_points() {
        let s = soft_breaks("DisableTailoredExperiences not set \u{2192} 1");
        assert_eq!(
            s,
            "Disable\u{200B}Tailored\u{200B}Experiences not set \u{2192} 1"
        );
        assert_eq!(
            soft_breaks("Balanced \u{2192} High performance"),
            "Balanced \u{2192} High performance"
        );
        assert_eq!(
            soft_breaks("AllowTelemetry"),
            "AllowTelemetry",
            "short words stay"
        );
        assert_eq!(
            soft_breaks("Microsoft.OutlookForWindows_1.2026_x64").replace('\u{200B}', "|"),
            "Microsoft.|Outlook|For|Windows_|1.|2026_|x64"
        );
        let no_break = soft_breaks(&"x".repeat(60));
        assert!(no_break.split('\u{200B}').all(|p| p.len() <= 24));
    }

    #[test]
    fn sync_model_keeps_the_model_when_only_rows_change() {
        use slint::Model;
        let current = model(vec![1, 2, 3]);
        // Same row count: rows are updated in the same model (so Slint keeps
        // the row elements and the scroll position).
        sync_model(current.clone(), vec![1, 5, 3], |_| {
            panic!("must not replace the model")
        });
        assert_eq!(current.iter().collect::<Vec<_>>(), [1, 5, 3]);
        // A different row count needs a new model.
        let mut replaced = None;
        sync_model(current.clone(), vec![1, 2], |m| replaced = Some(m));
        assert_eq!(replaced.unwrap().iter().collect::<Vec<_>>(), [1, 2]);
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn chips_fit_the_budget() {
        let short = names(&["Steam", "Discord", "Firefox", "VLC", "Git"]);
        assert_eq!(fit_chips(&short, 4, 34), 3);
        assert_eq!(fit_chips(&short, 2, 34), 2, "never more than max");
        let long = names(&["A very long application name here", "Steam"]);
        assert_eq!(fit_chips(&long, 4, 34), 1, "always shows at least one");
        assert_eq!(fit_chips(&[], 4, 34), 0);
    }
}
