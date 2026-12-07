use crate::theme::{ink, rgb};

use crate::i18n::text as tr;

use std::{
    io::{Cursor, Read as _},
    sync::{Arc, Mutex},
};

use anyhow::{Context as _, Result, bail};
use calamine::{Data, DataRef, Reader, SheetType, SheetVisible, Xlsx};
use gpui::{
    Div, FontWeight, ListHorizontalSizingBehavior, SharedString, UniformListScrollHandle, div,
    prelude::*, px,
};
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};

pub(super) const WORKBOOK_BYTES: usize = 24 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u128 = 128 * 1024 * 1024;
const MAX_ROWS: usize = 4096;
const MAX_COLUMNS: usize = 64;
const MAX_VALUES: usize = 80_000;
const ROW_HEIGHT: f32 = 25.;
const GUTTER_WIDTH: f32 = 48.;

type ReaderHandle = Arc<Mutex<Xlsx<Cursor<Vec<u8>>>>>;

pub(super) struct Workbook {
    pub names: Vec<SharedString>,
    pub selected: usize,
    pub sheet: Option<Result<Arc<Sheet>, SharedString>>,
    reader: ReaderHandle,
}

pub(super) struct Sheet {
    rows: Vec<Vec<(usize, SharedString)>>,
    columns: Vec<f32>,
    clipped: bool,
}

impl Workbook {
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))
            .context(tr("无法读取 XLSX 工作簿"))?;
        if archive.len() > 8192 {
            bail!(tr("工作簿超过预览大小限制，请下载查看"));
        }
        let mut expanded = 0;
        for index in 0..archive.len() {
            expanded += u128::from(archive.by_index_raw(index)?.size());
            if expanded > MAX_EXPANDED_BYTES {
                bail!(tr("工作簿超过预览大小限制，请下载查看"));
            }
        }
        drop(archive);
        let reader = Xlsx::new(Cursor::new(bytes)).context(tr("无法读取 XLSX 工作簿"))?;
        let names: Vec<_> = reader
            .sheets_metadata()
            .iter()
            .filter(|sheet| {
                sheet.typ == SheetType::WorkSheet && sheet.visible == SheetVisible::Visible
            })
            .map(|sheet| SharedString::from(sheet.name.clone()))
            .collect();
        let name = names.first().context(tr("此工作簿没有可预览的工作表"))?;
        let reader = Arc::new(Mutex::new(reader));
        let sheet = Some(Self::read_sheet(&reader, name));
        Ok(Self {
            names,
            selected: 0,
            sheet,
            reader,
        })
    }

    pub fn reader_for(
        &self,
        index: usize,
    ) -> Option<impl FnOnce() -> Result<Arc<Sheet>, SharedString> + Send + use<>> {
        let name = self.names.get(index)?.clone();
        let reader = self.reader.clone();
        Some(move || Self::read_sheet(&reader, &name))
    }

    fn read_sheet(reader: &ReaderHandle, name: &str) -> Result<Arc<Sheet>, SharedString> {
        let mut reader = reader
            .lock()
            .map_err(|_| SharedString::from(tr("无法读取工作表")))?;
        Sheet::read(&mut reader, name)
            .map(Arc::new)
            .map_err(|error| error.to_string().into())
    }
}

impl Sheet {
    pub(super) fn from_csv(text: &str, shortened: bool) -> Option<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // A marker after a shortened prefix belongs to the unfinished record (or
        // starts its own record after a real terminator). Never display that record.
        let tail: &[u8] = if shortened { b"x" } else { b"" };
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes().chain(tail));
        let mut record = csv::StringRecord::new();
        let mut sheet = Self {
            rows: Vec::new(),
            columns: Vec::new(),
            clipped: false,
        };
        let mut retained = 0;
        while reader.read_record(&mut record).ok()? {
            if shortened && reader.position().byte() > text.len() as u64 {
                break;
            }
            let n = record.len().min(MAX_COLUMNS);
            let used = record.iter().take(n).filter(|field| !field.is_empty()).count();
            if sheet.rows.len() == MAX_ROWS || retained + used > MAX_VALUES {
                sheet.clipped = true;
                break;
            }
            sheet.clipped |= n < record.len();
            if sheet.columns.len() < n {
                sheet.columns.resize(n, 92.);
            }
            let mut cells = Vec::with_capacity(used);
            for (column, value) in record.iter().take(n).enumerate() {
                if value.is_empty() {
                    continue;
                }
                measure_column(&mut sheet.columns, column, value);
                let display = if value.len() > 240 || value.contains(['\r', '\n']) {
                    let mut chars = value
                        .chars()
                        .map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c });
                    let mut short = chars.by_ref().take(240).collect::<String>();
                    if chars.next().is_some() {
                        short.push('…');
                    }
                    short
                } else {
                    value.to_owned()
                };
                cells.push((column, display.into()));
            }
            retained += used;
            sheet.rows.push(cells);
        }
        if shortened && sheet.rows.is_empty() {
            None
        } else {
            Some(sheet)
        }
    }

    fn read(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Result<Self> {
        let mut source = book
            .worksheet_cells_reader(name)
            .context(tr("无法读取工作表"))?;
        let dimensions = source.dimensions();
        let mut clipped =
            dimensions.end.0 as usize >= MAX_ROWS || dimensions.end.1 as usize >= MAX_COLUMNS;
        let mut columns: Vec<f32> = Vec::new();
        let mut rows: Vec<Vec<(usize, SharedString)>> = Vec::new();
        let mut retained = 0;
        while let Some(cell) = source
            .next_cell_with_formula()
            .context(tr("工作表内容无法解析"))?
        {
            let (row, column) = (cell.pos.0 as usize, cell.pos.1 as usize);
            if row >= MAX_ROWS || retained >= MAX_VALUES {
                clipped = true;
                break;
            }
            if column >= MAX_COLUMNS {
                clipped = true;
                continue;
            }
            let value = match cell.value {
                DataRef::Empty => cell
                    .formula
                    .map_or_else(String::new, |formula| format!("={formula}")),
                DataRef::DateTime(date) => date.as_datetime().map_or_else(
                    || date.to_string(),
                    |date| {
                        if date.time() == chrono::NaiveTime::MIN {
                            date.date().format("%Y-%m-%d").to_string()
                        } else {
                            date.format("%Y-%m-%d %H:%M:%S").to_string()
                        }
                    },
                ),
                DataRef::String(value) => value,
                value => Data::from(value).to_string(),
            };
            if value.is_empty() {
                continue;
            }
            let value = crate::session::compact_preview(&value, 240);
            measure_column(&mut columns, column, &value);
            if rows.len() <= row {
                rows.resize_with(row + 1, Vec::new);
            }
            rows[row].push((column, value));
            retained += 1;
        }
        for row in &mut rows {
            row.sort_by_key(|(column, _)| *column);
        }
        Ok(Self {
            rows,
            columns,
            clipped,
        })
    }
}

fn measure_column(columns: &mut Vec<f32>, column: usize, value: &str) {
    let width = value
        .chars()
        .take(40)
        .map(|ch| if ch.is_ascii() { 7. } else { 12. })
        .sum::<f32>()
        + 18.;
    if columns.len() <= column {
        columns.resize(column + 1, 92.);
    }
    columns[column] = columns[column].max(width.min(248.));
}

pub(super) fn grid(sheet: Arc<Sheet>, scroll: &UniformListScrollHandle) -> Div {
    if sheet.rows.is_empty() {
        return super::preview_status(Some(tr("此工作表为空").into()));
    }
    let count = sheet.rows.len();
    let clipped = sheet.clipped;
    let columns = sheet.columns.len();
    let width = GUTTER_WIDTH + sheet.columns.iter().sum::<f32>();
    let list = gpui::uniform_list("workbook-grid", count + 1, move |range, _, _| {
        range
            .map(|index| {
                let cells = index.checked_sub(1).and_then(|index| sheet.rows.get(index));
                let mut values = cells.into_iter().flatten().peekable();
                let header = index == 0;
                let line = div()
                    .h(px(ROW_HEIGHT))
                    .w(px(width))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(0xe8ecf1))
                    .text_size(px(12.))
                    .when(header, |line| {
                        line.bg(rgb(0xf0f3f7)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!header && index % 2 == 0, |line| line.bg(rgb(0xfafbfd)))
                    .child(
                        div()
                            .w(px(GUTTER_WIDTH))
                            .h_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_end()
                            .pr_2()
                            .bg(rgb(0xf4f6f9))
                            .border_r_1()
                            .border_color(rgb(0xe0e6ee))
                            .text_size(px(11.))
                            .text_color(ink(0x768294))
                            .child(if header {
                                String::new()
                            } else {
                                index.to_string()
                            }),
                    );
                line.children(sheet.columns.iter().enumerate().map(|(column, width)| {
                    let value = if header {
                        column_name(column).into()
                    } else if values
                        .peek()
                        .is_some_and(|(position, _)| *position == column)
                    {
                        values
                            .next()
                            .map(|(_, value)| value.clone())
                            .unwrap_or_default()
                    } else {
                        SharedString::default()
                    };
                    let tip = value.clone();
                    div()
                        .id(("sheet-cell", index * MAX_COLUMNS + column))
                        .w(px(*width))
                        .h_full()
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_2()
                        .border_r_1()
                        .border_color(rgb(0xe8ecf1))
                        .min_w_0()
                        .when(!header && !value.is_empty(), |cell| {
                            cell.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        })
                        .child(div().truncate().child(value))
                }))
            })
            .collect()
    })
    .track_scroll(scroll)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .flex_1()
    .min_h_0();
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(list)
                .child(Scrollbar::vertical(scroll))
                .child(Scrollbar::horizontal(scroll)),
        )
        .when(clipped, |preview| {
            preview.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(ink(0x768294))
                    .child(crate::i18n::format_text!(
                        "预览前 {count} 行、{columns} 列，下载可查看完整工作表", "Showing the first {count} rows and {columns} columns. Download the workbook to see the rest."
                    )),
            )
        })
}

fn column_name(index: usize) -> String {
    let letter = |offset| (b'A' + offset as u8) as char;
    if index < 26 {
        letter(index).to_string()
    } else {
        format!("{}{}", letter(index / 26 - 1), letter(index % 26))
    }
}

#[cfg(test)]
mod csv_tests {
    use super::*;

    #[test]
    fn quoted_fields_bom_empty_columns_and_literal_values() {
        let text = "\u{feff}文件名,格式,备注,编号,\r\n\"a,b.png\",PNG,\"say \"\"hi\"\"\nnext\",001,\r\n=1+2,TXT\r\n";
        let sheet = Sheet::from_csv(text, false).unwrap();
        assert_eq!(sheet.columns.len(), 5);
        assert_eq!(sheet.rows.len(), 3);
        assert_eq!(sheet.rows[0][0].1.as_ref(), "文件名");
        assert_eq!(sheet.rows[1][0].1.as_ref(), "a,b.png");
        assert_eq!(sheet.rows[1][2].1.as_ref(), "say \"hi\" next");
        assert_eq!(sheet.rows[1][3].1.as_ref(), "001");
        assert_eq!(sheet.rows[2][0].1.as_ref(), "=1+2");
        assert!(!sheet.clipped);
    }

    #[test]
    fn a_truncated_prefix_keeps_complete_records_even_at_a_line_boundary() {
        for prefix in ["a,b\r\n", "a,b\n1,", "a,b\n1,\"unfinished\n"] {
            assert_eq!(Sheet::from_csv(prefix, true).unwrap().rows.len(), 1);
        }
        assert!(Sheet::from_csv("\"unfinished\n", true).is_none());
        assert_eq!(Sheet::from_csv("a,b", false).unwrap().rows.len(), 1);
    }

    #[test]
    fn csv_limits_and_empty_fields_do_not_shift_cells() {
        let sheet = Sheet::from_csv(",x,,y,", false).unwrap();
        assert_eq!(sheet.columns.len(), 5);
        assert_eq!(
            sheet.rows[0].iter().map(|(c, _)| *c).collect::<Vec<_>>(),
            [1, 3]
        );
        let wide = Sheet::from_csv(&",".repeat(MAX_COLUMNS + 1), false).unwrap();
        assert_eq!(wide.columns.len(), MAX_COLUMNS);
        assert!(wide.clipped);
        let tall = Sheet::from_csv(&"a\n".repeat(MAX_ROWS + 1), false).unwrap();
        assert_eq!(tall.rows.len(), MAX_ROWS);
        assert!(tall.clipped);
        let line = "x,".repeat(62) + "x\n";
        let dense = Sheet::from_csv(&line.repeat(MAX_VALUES / 63 + 1), false).unwrap();
        assert!(dense.clipped);
        assert_eq!(dense.rows.len(), MAX_VALUES / 63);
        assert!(dense.rows.iter().all(|r| r.len() == 63));
    }
}
