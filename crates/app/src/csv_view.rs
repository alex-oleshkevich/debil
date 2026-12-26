//! CSV files as a table that can be sorted.

use crate::theme::palette;
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::*;
use std::cmp::Ordering;
use std::path::Path;

/// Rows that tell how wide a column is.
const LOOKED_AT: usize = 200;

pub fn is_table(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv"))
}

#[derive(Default)]
struct Csv {
    text: SharedString,
    head: Vec<String>,
    rows: Vec<Vec<String>>,
    /// Which row stands where.
    order: Vec<usize>,
    widths: Vec<f32>,
    /// Columns of numbers, which stand under each other from the right.
    numbers: Vec<bool>,
}

impl Csv {
    fn read(text: SharedString) -> Result<Self, String> {
        let mut rows = vec![];
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(delimiter(&text))
            .from_reader(text.as_bytes());
        for record in reader.records() {
            let record = record.map_err(|e| e.to_string())?;
            rows.push(record.iter().map(str::to_owned).collect::<Vec<_>>());
        }
        let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
        let widths = (0..columns).map(|column| {
            let cells = rows
                .iter()
                .take(LOOKED_AT)
                .filter_map(|row| row.get(column));
            let longest = cells.map(|cell| cell.chars().count()).max();
            (longest.unwrap_or_default() as f32 * 8. + 28.).clamp(64., 360.)
        });
        let widths = widths.collect();
        let numbers = (0..columns).map(|column| {
            let cells = rows.iter().skip(1).take(LOOKED_AT);
            let mut cells = cells
                .filter_map(|row| row.get(column))
                .filter(|cell| !cell.trim().is_empty())
                .peekable();
            cells.peek().is_some() && cells.all(|cell| cell.trim().parse::<f64>().is_ok())
        });
        let numbers = numbers.collect();
        let mut head = if rows.is_empty() {
            vec![]
        } else {
            rows.remove(0)
        };
        head.resize(columns, String::new());
        Ok(Self {
            order: (0..rows.len()).collect(),
            text,
            head,
            rows,
            widths,
            numbers,
        })
    }

    fn cell(&self, row: usize, column: usize) -> &str {
        let row = self.order.get(row).and_then(|row| self.rows.get(*row));
        row.and_then(|row| row.get(column))
            .map_or("", String::as_str)
    }

    fn sort(&mut self, column: usize, sort: ColumnSort) {
        self.order = (0..self.rows.len()).collect();
        let cell = |row: &usize| self.rows[*row].get(column).map_or("", String::as_str);
        match sort {
            ColumnSort::Default => {}
            ColumnSort::Ascending => self.order.sort_by(|a, b| compare(cell(a), cell(b))),
            ColumnSort::Descending => self.order.sort_by(|a, b| compare(cell(b), cell(a))),
        }
    }
}

/// Many programs write a semicolon where the comma is part of numbers.
fn delimiter(text: &str) -> u8 {
    let first = text.lines().next().unwrap_or_default();
    let count = |c: u8| first.bytes().filter(|b| *b == c).count();
    // The last of equals wins.
    let marks = *b"|\t;,";
    let most = marks.into_iter().max_by_key(|mark| count(*mark));
    most.unwrap_or(b',')
}

/// Numbers by their size and before words.
fn compare(a: &str, b: &str) -> Ordering {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(a), Ok(b)) => a.total_cmp(&b),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

impl TableDelegate for Csv {
    fn columns_count(&self, _: &App) -> usize {
        self.head.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.order.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let column = Column::new(index.to_string(), visible(&self.head[index]))
            .width(px(self.widths[index]))
            .sortable()
            .movable(false);
        match self.numbers[index] {
            true => column.text_right(),
            false => column,
        }
    }

    fn perform_sort(
        &mut self,
        column: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort(column, sort);
        cx.notify();
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .truncate()
            .child(visible(self.cell(row, column)).replace('\n', " "))
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let text = match self.head.is_empty() {
            true => "This file is empty.",
            false => "This table has no rows.",
        };
        div().p_4().text_color(palette(cx).soft).child(text)
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.cell(row, column).to_owned().into())
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let cells: Vec<_> = (0..self.head.len())
            .map(|column| self.cell(row, column))
            .collect();
        // Tabs are what spreadsheets take.
        let text = cells.join("\t");
        menu.item(
            PopupMenuItem::new("Copy row")
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                }),
        )
    }
}

/// The table of `text`, which is read again when it changes.
pub fn table(
    id: SharedString,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let state = window.use_keyed_state(id, cx, |window, cx| {
        TableState::new(Csv::default(), window, cx)
    });
    if state.read(cx).delegate().text != text {
        match Csv::read(text) {
            Ok(csv) => state.update(cx, |state, cx| {
                *state.delegate_mut() = csv;
                state.refresh(cx);
            }),
            Err(error) => {
                return div()
                    .p_4()
                    .child(format!("This is not a table: {}", visible(&error)))
                    .into_any_element();
            }
        }
    }
    DataTable::new(&state).small().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn rows_may_differ_and_cells_may_hold_the_separator() {
        let csv = Csv::read("name,size\n\"a, b\",10\nc,9,more\n".into()).unwrap();
        assert_eq!(csv.head, ["name", "size", ""]);
        assert_eq!(csv.cell(0, 0), "a, b");
        assert_eq!(csv.cell(0, 2), "");
        assert_eq!(csv.cell(1, 2), "more");
        assert_eq!(csv.numbers, [false, true, false]);
        assert!(Csv::read("".into()).unwrap().head.is_empty());
        assert_eq!(Csv::read("a;b\n1,5;2".into()).unwrap().cell(0, 0), "1,5");
        assert_eq!(Csv::read("a\tb\n1\t2".into()).unwrap().cell(0, 1), "2");
    }

    #[::core::prelude::v1::test]
    fn numbers_are_sorted_by_size() {
        let mut csv = Csv::read("n\n10\nword\n9\n".into()).unwrap();
        let shown = |csv: &Csv| [0, 1, 2].map(|row| csv.cell(row, 0).to_owned());
        csv.sort(0, ColumnSort::Ascending);
        assert_eq!(shown(&csv), ["9", "10", "word"]);
        csv.sort(0, ColumnSort::Default);
        assert_eq!(shown(&csv), ["10", "word", "9"]);
    }
}
