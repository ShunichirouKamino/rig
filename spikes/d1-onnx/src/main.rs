//! 検証 7: d1-2B の ONNX 版 (LiquidAI/d1-2B-ONNX の decoder_q4) を Rust の ort でプロセス内に読み込み、1 回計算できるか。
//!
//! 前処理 (状態と質問を 1 行に詰める) と後処理 (logits → 選択肢の確率) はまだ無い。
//! ここで見るのは「グラフが読めて、ダミー入力で前向き計算が通るか」と、その時間・メモリだけ。
//!
//! 使い方: `d1-onnx <decoder_q4.onnx> [トークン数]`

use std::time::Instant;

use anyhow::Result;
use ort::session::Session;
use ort::value::Tensor;

const HIDDEN: usize = 2048;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .unwrap_or_else(|| ".host-models/d1-2b-onnx/onnx/decoder_q4.onnx".into());
    let n: usize = args.next().map(|s| s.parse()).transpose()?.unwrap_or(256);
    // 質問 1 つ (末尾 16 トークン) と、答えを読む位置 1 つ
    let q = 16;

    println!("ONNX Runtime を読み込み中: {path}");
    let started = Instant::now();
    let env = ort::init().with_name("d1-onnx").build()?;
    let mut session = Session::builder(&env)?.commit_from_file(&path)?;
    println!("読み込み {:.1} 秒 / {}", started.elapsed().as_secs_f64(), memory());
    for input in session.inputs() {
        println!("  入力 {}", input.name());
    }

    let ids: Vec<i64> = (0..n as i64).map(|i| 1000 + (i * 7919) % 29000).collect();
    let question_ids: Vec<i64> = (0..n).map(|i| if i < n - q { -1 } else { 0 }).collect();
    for round in 0..3 {
        let started = Instant::now();
        let outputs = session.run(ort::inputs![
            "input_ids" => Tensor::from_array(([1, n], ids.clone()))?,
            "attention_mask" => Tensor::from_array(([1, n], vec![1i64; n]))?,
            "position_ids" => Tensor::from_array(([1, n], (0..n as i64).collect::<Vec<_>>()))?,
            "image_features" => Tensor::from_array(([0, HIDDEN], Vec::<f32>::new()))?,
            "video_features" => Tensor::from_array(([0, HIDDEN], Vec::<f32>::new()))?,
            "question_ids" => Tensor::from_array(([1, n], question_ids.clone()))?,
            "slot_positions" => Tensor::from_array(([1], vec![n as i64 - 1]))?,
        ])?;
        let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
        let finite = logits.iter().all(|v| v.is_finite());
        println!(
            "計算 {round}: {:.2} 秒 / logits {shape:?} 有限={finite} / {}",
            started.elapsed().as_secs_f64(),
            memory()
        );
    }
    Ok(())
}

/// 自プロセスのワーキングセット (Windows のみ)
fn memory() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set: usize,
            working_set: usize,
            rest: [usize; 6],
            private_usage: usize,
        }
        unsafe extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c = Counters {
            cb: size_of::<Counters>() as u32,
            ..Default::default()
        };
        // SAFETY: 自プロセスの擬似ハンドルと、大きさを合わせた構造体を渡すだけ
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        format!(
            "WS {} MB (ピーク {} MB) / private {} MB",
            c.working_set >> 20,
            c.peak_working_set >> 20,
            c.private_usage >> 20
        )
    }
    #[cfg(not(windows))]
    String::new()
}
