//! Rewrite a TOML array in place, keeping the comments and layout between its
//! elements.
//!
//! `toml_edit` splits the text between two elements over one value's suffix and
//! the next one's prefix, and keeps the text after the last one in the array's
//! trailing text. Joined, it divides at the first newline into the *tail* of
//! the element before it (its same-line comment) and the *lead* of the element
//! after it (the comment lines and indent above it).

use toml_edit::{Array, RawString, Value};

/// One element of a multi-line array with the text that moves with it.
struct Element {
    value: Value,
    lead: String,
    tail: String,
}

/// Replace the elements of `old` with `wanted`, in `wanted`'s order. An element
/// of `old` that `same` matches keeps its spelling, comments and indent; a
/// removed one takes only its own same-line comment with it.
pub(super) fn update_array(old: &mut Array, wanted: &Array, same: impl Fn(&Value, &Value) -> bool) {
    if old.len() == wanted.len() && old.iter().zip(wanted).all(|(a, b)| same(a, b)) {
        return;
    }
    let gaps = gaps(old);
    if gaps.iter().any(|gap| gap.contains('\n')) {
        update_lines(old, &gaps, wanted, same);
    } else {
        update_one_line(old, &gaps, wanted, same);
    }
}

fn text(raw: Option<&RawString>) -> &str {
    raw.and_then(RawString::as_str).unwrap_or_default()
}

/// The text before each element of `array` and after the last one, commas
/// left out: one more entry than there are elements.
fn gaps(array: &Array) -> Vec<String> {
    let mut gaps = Vec::with_capacity(array.len().saturating_add(1));
    let mut suffix = "";
    for value in array {
        gaps.push(format!("{suffix}{}", text(value.decor().prefix())));
        suffix = text(value.decor().suffix());
    }
    gaps.push(format!("{suffix}{}", text(Some(array.trailing()))));
    gaps
}

fn update_one_line(
    old: &mut Array,
    gaps: &[String],
    wanted: &Array,
    same: impl Fn(&Value, &Value) -> bool,
) {
    let (first, separator) = match old.get(0) {
        Some(value) => (
            text(value.decor().prefix()).to_owned(),
            old.get(1)
                .map_or(" ", |second| text(second.decor().prefix()))
                .to_owned(),
        ),
        None => (String::new(), " ".to_owned()),
    };
    let closing = gaps.last().cloned().unwrap_or_default();
    let mut existing: Vec<Option<Value>> = old.iter().cloned().map(Some).collect();

    old.clear();
    for (position, wanted_value) in wanted.iter().enumerate() {
        let mut value =
            take_match(&mut existing, wanted_value, &same).unwrap_or_else(|| wanted_value.clone());
        let prefix = if position == 0 { &first } else { &separator };
        value.decor_mut().set_prefix(prefix.as_str());
        value.decor_mut().set_suffix("");
        old.push_formatted(value);
    }
    old.set_trailing(closing);
    if old.is_empty() {
        old.set_trailing_comma(false);
    }
}

/// Take the first value of `existing` that `same` matches with `wanted`.
fn take_match(
    existing: &mut [Option<Value>],
    wanted: &Value,
    same: &impl Fn(&Value, &Value) -> bool,
) -> Option<Value> {
    existing
        .iter_mut()
        .find(|slot| slot.as_ref().is_some_and(|value| same(value, wanted)))
        .and_then(Option::take)
}

/// `text` split before its first newline; without one it is all second part.
fn split_first_line(text: &str) -> (&str, &str) {
    text.find('\n').map_or(("", text), |at| text.split_at(at))
}

/// The indent an element with this `lead` starts its line with.
fn indent_of(lead: &str) -> Option<&str> {
    lead.rsplit_once('\n').map(|(_, indent)| indent)
}

/// Put the comment lines `carried` over from removed elements before `next`.
fn carry_over(carried: &str, next: &str, indent: &str) -> String {
    if carried.is_empty() || next.starts_with('\n') || next.starts_with("\r\n") {
        format!("{carried}{next}")
    } else {
        format!("{carried}\n{indent}{}", next.trim_start())
    }
}

/// `before` then `after`, on separate lines when `before` ends in a comment.
fn join(before: &str, after: &str) -> String {
    if before.contains('#') && !after.starts_with('\n') && !after.starts_with("\r\n") {
        format!("{before}\n{after}")
    } else {
        format!("{before}{after}")
    }
}

fn update_lines(
    old: &mut Array,
    gaps: &[String],
    wanted: &Array,
    same: impl Fn(&Value, &Value) -> bool,
) {
    let mut gaps = gaps.iter();
    let (opening, mut lead) = split_first_line(gaps.next().map_or("", String::as_str));
    let mut closing = "";
    let mut elements = Vec::with_capacity(old.len());
    for (value, gap) in old.iter().zip(gaps) {
        let (tail, rest) = split_first_line(gap);
        elements.push(Element {
            value: value.clone(),
            lead: lead.to_owned(),
            tail: tail.to_owned(),
        });
        lead = rest;
        closing = rest;
    }
    if elements.is_empty() {
        closing = lead;
    }
    let indent = elements
        .iter()
        .find_map(|element| indent_of(&element.lead))
        .unwrap_or("  ")
        .to_owned();

    // Which old element each wanted one takes over.
    let mut matched: Vec<Option<usize>> = vec![None; elements.len()];
    let order: Vec<Option<usize>> = wanted
        .iter()
        .enumerate()
        .map(|(position, wanted_value)| {
            let (index, slot) = elements
                .iter()
                .zip(matched.iter_mut())
                .enumerate()
                .find(|(_, (element, slot))| slot.is_none() && same(&element.value, wanted_value))
                .map(|(index, (_, slot))| (index, slot))?;
            *slot = Some(position);
            Some(index)
        })
        .collect();

    // A removed element's comment lines stay where it was.
    let mut carried = String::new();
    for (element, slot) in elements.iter_mut().zip(&matched) {
        if slot.is_some() {
            element.lead = carry_over(&carried, &element.lead, &indent);
            carried.clear();
        } else if element.lead.contains('#')
            && let Some((comments, _)) = element.lead.rsplit_once('\n')
        {
            carried.push_str(comments);
        }
    }
    let closing = carry_over(&carried, closing, "");

    old.clear();
    let mut before = opening.to_owned();
    for (wanted_value, index) in wanted.iter().zip(order) {
        let (mut value, lead, tail) = match index.and_then(|at| elements.get(at)) {
            Some(element) => (
                element.value.clone(),
                element.lead.as_str().to_owned(),
                element.tail.clone(),
            ),
            None => (wanted_value.clone(), format!("\n{indent}"), String::new()),
        };
        // An element that shared the opening line needs a space elsewhere.
        let lead = if lead.is_empty() && !old.is_empty() {
            " ".to_owned()
        } else {
            lead
        };
        value.decor_mut().set_prefix(join(&before, &lead));
        value.decor_mut().set_suffix("");
        old.push_formatted(value);
        before = tail;
    }
    let trailing = join(&before, &closing);
    let comma = !old.is_empty() && (trailing.contains('\n') || old.trailing_comma());
    old.set_trailing(trailing);
    old.set_trailing_comma(comma);
}

#[cfg(test)]
mod tests {
    use super::update_array;
    use toml_edit::{Array, DocumentMut, Value};

    /// Rewrite the array `a` of `source` to hold `wanted`.
    fn rewrite(source: &str, wanted: &[&str]) -> String {
        let mut document: DocumentMut = source.parse().expect("valid TOML");
        let wanted: Array = wanted.iter().copied().collect();
        let old = document
            .get_mut("a")
            .and_then(|item| item.as_value_mut())
            .and_then(Value::as_array_mut)
            .expect("array `a`");
        update_array(old, &wanted, |old, new| old.as_str() == new.as_str());
        let written = document.to_string();
        written.parse::<toml::Table>().expect("still valid TOML");
        written
    }

    #[test]
    fn adds_the_comma_before_the_last_elements_comment() {
        assert_eq!(
            rewrite("a = [\n  \"x\" # last\n]\n", &["x", "y"]),
            "a = [\n  \"x\", # last\n  \"y\",\n]\n"
        );
    }

    #[test]
    fn an_emptied_list_keeps_its_comment_lines() {
        assert_eq!(
            rewrite("a = [ # head\n  # note\n  \"x\", # gone\n]\n", &[]),
            "a = [ # head\n  # note\n]\n"
        );
    }

    #[test]
    fn reordering_moves_each_comment_with_its_element() {
        assert_eq!(
            rewrite(
                "a = [\n  # about x\n  \"x\", # x\n  'y', # y\n]\n",
                &["y", "x"]
            ),
            "a = [\n  'y', # y\n  # about x\n  \"x\", # x\n]\n"
        );
    }

    #[test]
    fn comment_lines_of_a_removed_element_move_to_the_next_kept_one() {
        assert_eq!(
            rewrite("a = [\n  # about x\n  \"x\",\n  \"y\",\n]\n", &["y"]),
            "a = [\n  # about x\n  \"y\",\n]\n"
        );
    }

    #[test]
    fn elements_sharing_a_line_stay_together() {
        assert_eq!(
            rewrite("a = [\n  \"x\", \"y\",\n]\n", &["x", "y", "z"]),
            "a = [\n  \"x\", \"y\",\n  \"z\",\n]\n"
        );
    }

    #[test]
    fn a_one_line_list_keeps_its_spacing() {
        assert_eq!(
            rewrite("a = [ \"x\",\"y\" ]\n", &["y", "x", "z"]),
            "a = [ \"y\",\"x\",\"z\" ]\n"
        );
        assert_eq!(rewrite("a = []\n", &["x", "y"]), "a = [\"x\", \"y\"]\n");
        assert_eq!(rewrite("a = [\"x\"]\n", &[]), "a = []\n");
    }
}
