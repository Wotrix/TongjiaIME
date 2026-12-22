use std::{fs, path::PathBuf};
use tj_reranker::*;
fn event(i: usize) -> Event {
    let mut rows = vec![
        Row {
            x: [0.; WIDTH],
            movable: true,
            challenge: true
        };
        3
    ];
    rows[0].x[0] = -1.;
    rows[1].x[0] = -2.;
    rows[2].x[0] = -3.;
    let gold_idx = if i.is_multiple_of(3) { 0 } else { 2 };
    rows[gold_idx].x[18] = 1.;
    Event {
        schema: SCHEMA,
        ts: 100 + i as u64,
        slow: false,
        rows,
        display: vec![0, 1, 2],
        gold_idx,
        initial: None,
    }
}
fn test_root(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "tj-personal-{tag}-{}-{}",
        std::process::id(),
        now()
    ))
}
#[test]
fn journal_recovers_after_partial_line_and_keeps_time_order() {
    let dir = test_root("journal");
    let store = Store::new(dir.clone());
    let mut state = store.state().unwrap();
    for i in (0..15).rev() {
        store.append(&mut state, &event(i)).unwrap();
    }
    let file = dir.join("selection_events.jsonl");
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"{\"partial")
        .unwrap();
    assert_eq!(store.state().unwrap().total, 15);
    store.append(&mut state, &event(16)).unwrap();
    let rows = store.window().unwrap();
    assert_eq!(rows.len(), 16);
    assert_eq!(rows[0].ts, 100);
    let log = fs::read_to_string(file).unwrap();
    for key in ["pinyin", "committed", "text", "context", "exe"] {
        assert!(!log.contains(key))
    }
    store.reset().unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
fn restart_compacts_window_without_resetting_the_sequence() {
    use std::io::{BufWriter, Write};
    let dir = test_root("window");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("selection_events.jsonl");
    let mut out = BufWriter::new(fs::File::create(&path).unwrap());
    for i in 0..WINDOW + 3 {
        writeln!(
            out,
            r#"{{"seq":{},"event":{}}}"#,
            i + 1,
            serde_json::to_string(&event(i)).unwrap()
        )
        .unwrap();
    }
    out.flush().unwrap();
    drop(out);
    let store = Store::new(dir.clone());
    assert_eq!(store.state().unwrap().total, (WINDOW + 3) as u64);
    let log = fs::read_to_string(path).unwrap();
    assert_eq!(log.lines().count(), WINDOW);
    assert!(log.starts_with(r#"{"seq":4,"#));
    store.reset().unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
fn absence_and_corrupt_rows_are_safe() {
    assert!(Runtime::open(&test_root("missing")).is_err());
    let mut e = event(0);
    e.display[0] = 1;
    assert!(!e.valid());
    let mut e = event(1);
    e.rows[0].x[0] = f32::NAN;
    assert!(!e.valid());
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn native_train_replay_and_recovery() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/reranker/lib_lightgbm.dll");
    let rt = Runtime::open(
        &path
            .canonicalize()
            .expect("run scripts/fetch_lightgbm.ps1 first"),
    )
    .unwrap();
    let events: Vec<_> = (0..500).map(event).collect();
    assert!(train(&rt, &events, None, &|| true).is_err());
    let (model, report) = train(&rt, &events, None, &|| false).unwrap().unwrap();
    println!("synthetic holdout {report:?}");
    assert!(evaluate_gate(report));
    assert_eq!(report.n, 75);
    let dir = test_root("native");
    let store = Store::new(dir.clone());
    store.stage(&model).unwrap();
    let first = store.promote(&rt).unwrap();
    let portable = store.backup_model().unwrap();
    assert!(!portable.is_empty());
    let restored = Store::new(dir.join("restored"));
    assert!(restored.restore_model(Some(&rt), &portable, false).unwrap());
    assert!(!restored.restore_model(Some(&rt), &portable, false).unwrap());
    assert!(restored.restore_model(Some(&rt), &(portable.clone()+"bad"), true).is_err());
    assert_eq!(restored.backup_model().unwrap(), portable);
    assert_eq!(restored.current(&rt).unwrap().order(&events[1].rows, false, false).unwrap(), [0,2,1]);
    assert!(restored.restore_model(None, "", true).unwrap());
    assert!(restored.current(&rt).is_none());
    fs::remove_dir(dir.join("restored")).unwrap();
    assert_eq!(
        first.order(&events[1].rows, false, false).unwrap(),
        [0, 2, 1]
    );
    let mut times = Vec::new();
    let page = events[1]
        .rows
        .iter()
        .cycle()
        .take(9)
        .cloned()
        .collect::<Vec<_>>();
    for _ in 0..1000 {
        let start = std::time::Instant::now();
        std::hint::black_box(first.order(&page, false, false).unwrap());
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "9 candidates, 1000 warm predictions, P95 {:?}, P99 {:?}",
        times[949], times[989]
    );
    if !cfg!(debug_assertions) {
        assert!(times[949] < std::time::Duration::from_micros(200));
    }
    let same = evaluate(&events, Some(&first), &model, &|| false).unwrap();
    assert!(!evaluate_gate(same));
    // At cold start the first position is protected. A larger sample can
    // promote an eligible runner-up when there is a consistent signal.
    let mut mature: Vec<_> = (0..1500)
        .map(|i| {
            let mut e = event(i);
            e.rows.swap(1, 2);
            e.gold_idx = e.gold_idx.min(1);
            e
        })
        .collect();
    let (_, confounded) = train(&rt, &mature, Some(&first), &|| false)
        .unwrap()
        .unwrap();
    println!("synthetic conflicting signals {confounded:?}");
    assert_eq!(confounded.n, 225);
    assert!(confounded.top1 > 0. && confounded.ndcg5 > 0.);
    assert_eq!(confounded.lost_hits, 75);
    assert!(!evaluate_gate(confounded));
    // Tie the language scores so only the contextual preference
    // distinguishes these otherwise interchangeable candidates.
    for e in &mut mature {
        for row in &mut e.rows {
            row.x[0] = -1.;
        }
    }
    let (_, second) = train(&rt, &mature, Some(&first), &|| false)
        .unwrap()
        .unwrap();
    println!("synthetic contextual preference {second:?}");
    assert!(second.top1 > 0.5 && second.ndcg5 > 0., "{second:?}");
    assert!(evaluate_gate(second));
    store.stage(&model).unwrap();
    let active = dir.join("user_reranker.txt");
    let before = fs::read(&active).unwrap();
    fs::write(dir.join("user_reranker.new.txt"), "broken").unwrap();
    assert!(store.promote(&rt).is_err());
    assert_eq!(fs::read(&active).unwrap(), before);
    for _ in 0..2 {
        store.stage(&model).unwrap();
        store.promote(&rt).unwrap();
    }
    fs::write(&active, "broken").unwrap();
    assert_eq!(store.current(&rt).unwrap().samples, 500);
    fs::write(dir.join("user_reranker.bak.txt"), "broken").unwrap();
    assert!(store.current(&rt).is_none());
    store.reset().unwrap();
    let mut state = State::default();
    for e in &events {
        store.append(&mut state, e).unwrap();
    }
    let count = std::cell::Cell::new(0);
    let interrupted = store.cycle(&rt, None, &mut state, 123456, 180, &|| {
        count.set(count.get() + 1);
        count.get() >= 10
    });
    assert!(interrupted.is_err());
    assert_eq!(state.attempt, 0);
    assert!(!active.exists());
    store
        .cycle(&rt, None, &mut state, 123456, 180, &|| false)
        .unwrap();
    assert_eq!(store.state().unwrap().shadow, Some(500));
    for i in 500..600 {
        let mut bad = event(i);
        // A user can change their clock. Shadow data must be fresh by sequence.
        bad.ts = 1;
        bad.gold_idx = 1;
        store.append(&mut state, &bad).unwrap();
    }
    assert!(store
        .cycle(&rt, None, &mut state, 123457, 180, &|| false)
        .unwrap()
        .is_none());
    assert!(state.shadow.is_none());
    assert_eq!(state.last_report.unwrap().n, 100);
    assert!(state.last_report.unwrap().ndcg5 < 0.0);
    assert!(!active.exists() && !dir.join("user_reranker.new.txt").exists());
    store.reset().unwrap();
    fs::remove_dir(dir).unwrap();
}
