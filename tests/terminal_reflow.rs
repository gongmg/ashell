use std::sync::mpsc;

use ashell::terminal::{BackendCommand, BackendTx, TerminalTab};
use std::time::{Duration, Instant};

fn new_tab(cols: u16, rows: u16) -> TerminalTab {
    let (tx, _rx) = mpsc::channel::<BackendCommand>();
    let (event_tx, _event_rx) = mpsc::channel();
    let mut tab = TerminalTab::new_local("t".into(), "test".into(), BackendTx::Local(tx), event_tx);
    tab.resize(cols, rows);
    tab
}

fn snapshot_lines(tab: &TerminalTab) -> Vec<String> {
    let snapshot = tab.render_snapshot();
    let mut lines = vec![String::new(); snapshot.rows];
    for cell in &snapshot.cells {
        let row = cell.row.max(0) as usize;
        let col = cell.col.max(0) as usize;
        if row < lines.len() && col < snapshot.cols {
            while lines[row].chars().count() < col {
                lines[row].push(' ');
            }
            lines[row].push(cell.cell.c);
        }
    }
    lines
}

/// Merge wrapped grid rows back into logical lines.
fn logical_lines(tab: &TerminalTab) -> Vec<String> {
    let (_start, rows) = tab.full_grid_rows();
    let mut lines = Vec::new();
    let mut current = String::new();
    for row in rows {
        for (_, c) in row.cells {
            current.push(c);
        }
        if row.wrapped {
            continue;
        }
        let trimmed = current.trim_end().to_string();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
        current.clear();
    }
    if !current.trim().is_empty() {
        lines.push(current.trim_end().to_string());
    }
    lines
}

const PREFIX: &str =
    "2026-10-15 17:36:35.191 INFO  task.log.[taskAppId=TASK-814-38581-64914_running]:[84] - ";

#[test]
fn resize_gate_blocks_only_for_active_midline_streams() {
    let mut tab = new_tab(100, 30);

    // No output yet: resizing is always allowed.
    assert!(!tab.resize_would_break_stream());

    tab.feed(b"partial line without newline");
    assert!(
        tab.resize_would_break_stream(),
        "a fresh mid-line stream must defer the resize"
    );

    // Once the stream goes quiet, the resize is allowed again.
    tab.last_output_at = Some(Instant::now() - Duration::from_millis(400));
    assert!(!tab.resize_would_break_stream());
    assert!(tab.resize_deferred_since.is_none());

    // A stream that just finished a line (cursor back at column 0) is safe.
    tab.feed(b"\r\n");
    assert!(!tab.resize_would_break_stream());

    // The deferral must not hold forever: after the cap it lets the resize
    // through even while the cursor is still mid-line.
    tab.feed(b"partial again");
    assert!(tab.resize_would_break_stream());
    tab.resize_deferred_since = Some(Instant::now() - Duration::from_millis(2000));
    assert!(
        !tab.resize_would_break_stream(),
        "deferred resize must force-apply after the cap"
    );
    assert!(tab.resize_deferred_since.is_none());

    // Full-screen apps (alternate screen) manage their own redraw, so the
    // gate never applies to them.
    tab.feed(b"\x1b[?1049h\x1b[Hpartial in alt screen");
    assert!(tab.last_output_at.is_some());
    assert!(
        !tab.resize_would_break_stream(),
        "alternate-screen apps must not gate resizes"
    );
}

fn streaming_log_lines() -> Vec<String> {
    vec![
        format!("{PREFIX}one long streaming line that definitely wraps around the 100 column mark"),
        format!(
            "{PREFIX}[INFO];kyuubi.dlink.catalognames=zb_dev running, taskKey_814_38581_64914 task fail"
        ),
        format!("{PREFIX}tail line after the wrapped ones"),
    ]
}

#[test]
fn resize_reflow_keeps_log_text_intact() {
    let mut tab = new_tab(100, 30);

    let prefix =
        "2026-10-15 17:36:35.191 INFO  task.log.[taskAppId=TASK-814-38581-64914_running]:[84] - ";
    let mut stream = String::new();
    for line in [
        "SELECT",
        "    date_id,",
        "    full_date,",
        "    year_num,",
        "    month_num,",
        "    week_num,",
        "    is_weekend",
        "from",
        "dev.ods_central_demo_calendar /*+ OPTIONS(",
        "    'streaming' = 'true',",
        "    'scan.startup.interval' = '10 s',",
        "    'consumer.group.id' : \"\",",
        ") */",
    ] {
        stream.push_str(prefix);
        stream.push_str(line);
        stream.push_str("\r\n");
    }

    tab.feed(stream.as_bytes());

    // Grow the viewport the way the app does when the window or panels resize.
    tab.resize(166, 30);
    let lines = snapshot_lines(&tab);

    for (row, text) in lines.iter().enumerate() {
        println!("{row:02}: {text}");
    }

    let joined = lines.join("\n");
    assert!(
        joined.contains("'scan.startup.interval' = '10 s',"),
        "reflow lost part of a long line:\n{joined}"
    );

    // Oscillate sizes like toggling panels/sidebar repeatedly.
    let mut tab2 = new_tab(166, 30);
    tab2.feed(stream.as_bytes());
    for size in [100u16, 140, 110, 166, 90, 130, 166] {
        tab2.resize(size, 30);
    }
    let lines2 = snapshot_lines(&tab2);
    for (row, text) in lines2.iter().enumerate() {
        println!("B{row:02}: {text}");
    }
    let joined2 = lines2.join("\n");
    assert!(
        joined2.contains("'scan.startup.interval' = '10 s',"),
        "oscillating reflow lost part of a long line:\n{joined2}"
    );

    // Stream output while the viewport is resized mid-line, like a live log
    // tail running while the user drags the window or toggles panels.
    let mut tab3 = new_tab(100, 30);
    let long_line = format!(
        "{prefix}[INFO];kyuubi.dlink.catalognames=zb_dev running, taskKey_814_38581_64914 task fail"
    );
    let bytes = long_line.as_bytes();
    let split_at = bytes.len() / 3;
    tab3.feed(&bytes[..split_at]);
    tab3.resize(140, 30);
    tab3.feed(&bytes[split_at..2 * split_at]);
    tab3.resize(100, 30);
    tab3.feed(&bytes[2 * split_at..]);
    tab3.feed(b"\r\n");
    tab3.resize(166, 30);

    let lines3 = snapshot_lines(&tab3);
    for (row, text) in lines3.iter().enumerate() {
        println!("C{row:02}: {text}");
    }
    let (grid_start, all_rows) = tab3.full_grid_rows();
    println!("history rows: {} (start {grid_start})", all_rows.len());
    for (row, r) in all_rows.iter().enumerate() {
        let text: String = r.cells.iter().map(|(_, c)| c).collect();
        if !text.trim().is_empty() {
            println!(
                "H{:03} wrapped={}: {text}",
                grid_start + row as i32,
                r.wrapped
            );
        }
    }
    // Same stream, but every resize is applied while the cursor sits at
    // column 0 (i.e. between complete lines). This is the safe point the
    // app waits for before resizing a streaming terminal; resizes here must
    // keep every logical line intact instead of stranding wrap tails.
    let expected_lines = streaming_log_lines();
    let widths = [100u16, 140, 100, 166, 90, 130];
    for width in widths {
        let mut tab = new_tab(width, 30);
        for line in &expected_lines {
            let bytes = format!("{line}\r\n").into_bytes();
            let split = bytes.len() / 2;
            tab.feed(&bytes[..split]);
            tab.feed(&bytes[split..]);
            // Cursor is at column 0 between lines: safe to resize.
            tab.resize(width + 30, 30);
            tab.resize(width, 30);
        }

        let got = logical_lines(&tab);
        assert_eq!(
            got, expected_lines,
            "safe-point resizes at width {width} corrupted logical lines"
        );
    }
}
