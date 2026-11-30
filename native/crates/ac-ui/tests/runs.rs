use ac_term::{Cell, Rgb};
use ac_ui::term_view::{mono_font, row_runs};

const FG: Rgb = Rgb {
    r: 255,
    g: 255,
    b: 255,
};
const BG: Rgb = Rgb { r: 0, g: 0, b: 0 };

fn cell(col: u16, ch: char) -> Cell {
    Cell {
        col,
        ch,
        fg: FG,
        bg: BG,
        bold: false,
        italic: false,
        underline: false,
    }
}

/// The run that holds byte `at` of the text.
fn run_at(runs: &[gpui::TextRun], at: usize) -> &gpui::TextRun {
    let mut start = 0;
    for r in runs {
        if at < start + r.len {
            return r;
        }
        start += r.len;
    }
    panic!("no run at {at}");
}

#[test]
fn cursor_uses_grid_column_after_wide_char() {
    // "漢" takes columns 0-1, so "a" is column 2 and "b" is column 3.
    let cells = vec![cell(0, '漢'), cell(2, 'a'), cell(3, 'b')];
    let (text, runs) = row_runs(cells.into_iter(), Some(2), &mono_font());
    let a = text.find('a').unwrap();
    let b = text.find('b').unwrap();
    let inverted: gpui::Hsla = gpui::Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: 1.,
    }
    .into();
    assert_eq!(
        run_at(&runs, a).color,
        inverted,
        "the cursor must be on 'a'"
    );
    assert_ne!(
        run_at(&runs, b).color,
        inverted,
        "the cursor must not be on 'b'"
    );
}
