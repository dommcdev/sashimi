//! In-process Quire preview-path timings (what Sashimi would do linking quire crates).
//! usage: quirebench [--iters N] [--pdf-out DIR] FILE...
//! Prints one TSV row per file:
//! file kb cold_total engine_init open layout_p1 layout_p6 pdf_p1 warm_open warm_p1 full pages
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut iters = 5usize;
    let mut pdf_out: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--iters" => {
                iters = args[i + 1].parse().unwrap();
                args.drain(i..i + 2);
            }
            "--pdf-out" => {
                pdf_out = Some(args[i + 1].clone());
                args.drain(i..i + 2);
            }
            _ => i += 1,
        }
    }
    println!(
        "file\tkb\tcold_first_page_ms\tengine_init_ms\topen_ms\tlayout_p1_ms\tlayout_p6_ms\tpdf_p1_ms\twarm_open_ms\twarm_p1_ms\tfull_layout_ms\tpages"
    );

    // "Cold" = first document in a fresh process, mirroring Quire's app startup:
    // Engine::new (fontconfig) overlapped with read+parse on another thread.
    let mut engine: Option<quire_layout::Engine> = None;
    for path in &args {
        let name = std::path::Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let t_cold = Instant::now();
        let (eng_ms, open_ms, doc, bytes_len, eng) = std::thread::scope(|sc| {
            let need_engine = engine.is_none();
            let h = sc.spawn(move || {
                let t = Instant::now();
                let e = if need_engine {
                    Some(quire_layout::Engine::new())
                } else {
                    None
                };
                (e, ms(t))
            });
            let t = Instant::now();
            let bytes = std::fs::read(path).expect("read");
            let doc = quire_formats::open(&bytes, path);
            let open_ms = ms(t);
            let (e, eng_ms) = h.join().unwrap();
            (eng_ms, open_ms, doc, bytes.len(), e)
        });
        if let Some(e) = eng {
            engine = Some(e);
        }
        let eng = engine.as_mut().unwrap();
        let doc = match doc {
            Ok(d) => d,
            Err(e) => {
                println!("{name}\t{}\tERR {e}", bytes_len / 1024);
                continue;
            }
        };
        eng.clear_cache();
        let t = Instant::now();
        let l1 = eng.layout_upto(&doc, 1);
        let p1_ms = ms(t);
        let cold_ms = ms(t_cold);

        eng.clear_cache();
        let t = Instant::now();
        let _l6 = eng.layout_upto(&doc, 6);
        let p6_ms = ms(t);

        let t = Instant::now();
        let pdf = quire_pdf::export_pages(&doc, &l1, eng, Some(&[0]));
        let pdf_ms = ms(t);
        if let (Some(dir), Ok(b)) = (&pdf_out, &pdf) {
            let _ = std::fs::write(format!("{dir}/{name}.p1.pdf"), b);
        }

        // Warm: engine + font caches already up (long-lived Sashimi process), paragraph cache cleared.
        let mut wo = Vec::new();
        let mut wp = Vec::new();
        for _ in 0..iters {
            let t = Instant::now();
            let bytes = std::fs::read(path).unwrap();
            let d = quire_formats::open(&bytes, path).unwrap();
            wo.push(ms(t));
            eng.clear_cache();
            let t = Instant::now();
            let _ = eng.layout_upto(&d, 1);
            wp.push(ms(t));
        }
        eng.clear_cache();
        let t = Instant::now();
        let full = eng.layout(&doc);
        let full_ms = ms(t);
        println!(
            "{name}\t{}\t{cold_ms:.1}\t{eng_ms:.1}\t{open_ms:.1}\t{p1_ms:.1}\t{p6_ms:.1}\t{}\t{:.1}\t{:.1}\t{full_ms:.1}\t{}",
            bytes_len / 1024,
            pdf.as_ref()
                .map(|_| format!("{pdf_ms:.1}"))
                .unwrap_or_else(|e| format!("ERR {e}")),
            median(wo),
            median(wp),
            full.pages.len()
        );
    }
}
