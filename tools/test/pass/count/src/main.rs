//! trial
#![forbid(unsafe_code)]
use oer_analysis_elf::dwarf::Symbolizer;
use oer_analysis_elf::{Executable, SymbolKind};
use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::*;
use oer_portable_values_address_space::{Address, Image};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type At = Address<Image>;
const RUNS: Runs = Runs::base()
    .with(M)
    .with(C)
    .with(oer_analysis_riscv_execute::A)
    .with(Zba)
    .with(Zbb)
    .with(Zbs)
    .with(Zcb)
    .with(Zcmp)
    .with(Zicsr)
    .with(Zifencei);

struct Function {
    name: String,
    begin: u32,
    size: u32,
}
/// The place of an instruction: its function, and what it is of.
#[derive(Clone)]
struct Place {
    function: usize,
    steps: u32,
    owner: Option<bool>,
    inline: Vec<String>,
}
struct Frame {
    back: u32,
    steps: u32,
    owner: bool,
    function: usize,
}
struct Watcher<'a> {
    functions: &'a [Function],
    symbolizer: &'a Symbolizer,
    steps: &'a [&'a str],
    places: HashMap<u32, Place>,
    stack: Vec<Frame>,
    on: bool,
    frames: u64,
    by_function: BTreeMap<usize, u64>,
    lines: BTreeMap<usize, BTreeSet<u32>>,
    line_sum: BTreeMap<usize, u64>,
    by_step: Vec<u64>,
    runs: Vec<u64>,
    last_steps: u32,
    engine: u64,
    other: u64,
    by_inline: BTreeMap<(usize, String), u64>,
    pending: Option<(u32, u32)>,
    now: u32,
}
/// The path without generic arguments; of `<X as T>::f` and `<X>::f` the path of X, then f.
fn path(name: &str) -> String {
    let strip = |s: &str| {
        let mut out = String::new();
        let mut depth = 0_i32;
        let mut before = ' ';
        for c in s.chars() {
            match c {
                '<' => depth += 1,
                '>' if before != '-' => depth -= 1,
                _ if depth == 0 => out.push(c),
                _ => {}
            }
            before = c;
        }
        out
    };
    let plain = if let Some(rest) = name.strip_prefix('<') {
        let mut depth = 1;
        let mut end = rest.len();
        let mut before = ' ';
        for (i, c) in rest.char_indices() {
            match c {
                '<' => depth += 1,
                '>' if before != '-' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
            before = c;
        }
        let whole = &rest[..end];
        let mut depth = 0;
        let mut cut = whole.len();
        let mut before = ' ';
        for (i, c) in whole.char_indices() {
            match c {
                '<' => depth += 1,
                '>' if before != '-' => depth -= 1,
                ' ' if depth == 0 && whole[i..].starts_with(" as ") => {
                    cut = i;
                    break;
                }
                _ => {}
            }
            before = c;
        }
        let of = whole[..cut]
            .trim_start_matches(['&', '('])
            .trim_start_matches("mut ")
            .trim_start_matches("impl ");
        format!(
            "{}{}",
            if of.starts_with('<') {
                path(of)
            } else {
                strip(of)
            },
            strip(rest.get(end + 1..).unwrap_or(""))
        )
    } else {
        strip(name)
    };
    plain.replace("::::", "::")
}
fn ours(path: &str) -> Option<bool> {
    // The crate that wrote it: the innermost that is no library of the language decides.
    let first = path.split("::").next().unwrap_or("");
    if [
        "oer_protocols_ieee80211_testing_model",
        "oer_tools_test_pass_program",
        "emballoc",
    ]
    .contains(&first)
    {
        return Some(false);
    }
    if first.starts_with("oer_") {
        return Some(true);
    }
    None
}
fn short(path: &str) -> String {
    let parts: Vec<&str> = path
        .split("::")
        .filter(|p| !p.is_empty() && !p.starts_with("{impl"))
        .collect();
    parts[parts.len().saturating_sub(3)..].join("::")
}
impl Watcher<'_> {
    fn at(&mut self, pc: u32) -> Place {
        if let Some(p) = self.places.get(&pc) {
            return p.clone();
        }
        let i = self
            .functions
            .partition_point(|f| f.begin <= pc)
            .saturating_sub(1);
        let frames = self.symbolizer.frames(At::new(pc)).unwrap();
        let mut steps = 0;
        let mut owner = None;
        let mut inline = vec![];
        let mut names: Vec<String> = frames.iter().filter_map(|f| f.function.clone()).collect();
        if names.is_empty() {
            names.push(self.functions[i].name.clone());
        }
        for n in &names {
            let n = &path(n);
            if owner.is_none() {
                owner = ours(n);
            }
            let s = short(n);
            let closureless = s.split("::{closure").next().unwrap().to_string();
            let last = closureless.rsplit("::").next().unwrap();
            for (bit, step) in self.steps.iter().enumerate() {
                if ours(n) == Some(true) && last == *step {
                    steps |= 1 << bit;
                }
            }
            inline.push(s);
        }
        let p = Place {
            function: i,
            steps,
            owner,
            inline,
        };
        self.places.insert(pc, p.clone());
        p
    }
}
struct Both<'a, 'b>(&'b mut Watcher<'a>);
impl Watch for Both<'_, '_> {
    fn runs(&mut self, pc: At, _: u32) {
        let w = &mut *self.0;
        let pc = pc.get();
        if let Some((target, ra)) = w.pending.take()
            && target == pc
        {
            // A link: the return address lies behind the call.
            let from = w.now;
            let caller = w.at(from);
            let top = w
                .stack
                .last()
                .map_or((0, false, 0), |f| (f.steps, f.owner, f.back));
            if ra.wrapping_sub(from) <= 8 && ra > from {
                let owner = caller.owner.unwrap_or(top.1);
                w.stack.push(Frame {
                    back: ra,
                    steps: top.0 | caller.steps,
                    owner,
                    function: caller.function,
                });
            }
        }
        while w.stack.last().is_some_and(|f| f.back == pc) {
            w.stack.pop();
        }
        w.now = pc;
        if !w.on {
            return;
        }
        let p = w.at(pc);
        let (steps, owner) = w.stack.last().map_or((0, false), |f| (f.steps, f.owner));
        let mine = p.owner.unwrap_or(owner);
        let steps = steps | p.steps;
        if mine {
            w.engine += 1;
            *w.by_function.entry(p.function).or_default() += 1;
            w.lines.entry(p.function).or_default().insert(pc / 64);
            *w.by_inline
                .entry((p.function, p.inline[0].clone()))
                .or_default() += 1;
            for bit in 0..w.steps.len() {
                if steps >> bit & 1 != 0 {
                    w.by_step[bit] += 1;
                }
            }
            let new = steps & !w.last_steps;
            for bit in 0..w.steps.len() {
                if new >> bit & 1 != 0 {
                    w.runs[bit] += 1;
                }
            }
            w.last_steps = steps;
        } else {
            w.other += 1;
        }
    }
    fn touches(&mut self, _: Attempt, _: At, _: u32) {}
}
struct Port {
    mark: u32,
    marked: std::rc::Rc<std::cell::Cell<Option<u32>>>,
    called: std::rc::Rc<std::cell::Cell<Option<(u32, u32)>>>,
}
impl Bus for Port {
    fn load(&mut self, _: At, _: Width, _: At, _: Repeat) -> Loaded {
        Loaded::NotMine
    }
    fn store(&mut self, _: At, _: Width, _: u32, _: At) -> Stored {
        Stored::NotMine
    }
    fn call(&mut self, target: At, registers: &mut Registers) -> Called {
        self.called
            .set(Some((target.get(), registers.get(Reg::RA).unwrap_or(0))));
        if target.get() == self.mark {
            self.marked.set(registers.get(Reg::A0));
        }
        Called::NotTaken
    }
}
fn main() {
    let elf_path = std::env::args().nth(1).unwrap();
    let only = std::env::args().nth(2);
    let bytes = std::fs::read(&elf_path).unwrap();
    let elf = Executable::read(&bytes).unwrap();
    let symbolizer = Symbolizer::new(&bytes).unwrap();
    let mut functions: Vec<Function> = elf
        .symbols()
        .filter(|s| s.kind == SymbolKind::Text && s.size != 0)
        .map(|s| Function {
            name: s.demangled(),
            begin: s.address as u32,
            size: s.size as u32,
        })
        .collect();
    functions.sort_by_key(|f| f.begin);
    functions.dedup_by_key(|f| f.begin);
    let mark = functions
        .iter()
        .find(|f| f.name.ends_with("::mark"))
        .expect("the mark")
        .begin;
    let cases = elf
        .symbols()
        .find(|s| s.demangled().ends_with("::CASES"))
        .expect("the cases");
    let segment = elf
        .segments()
        .find(|s| s.address <= cases.address && cases.address < s.address + s.size)
        .unwrap();
    let table: Vec<u32> = segment
        .bytes(cases.address, cases.size as usize)
        .unwrap()
        .chunks(4)
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .collect();
    let steps = [
        "round",
        "transmitted",
        "received",
        "settled",
        "receive_round",
        "advance_places",
        "intake",
        "beat",
        "answers",
        "raises",
        "asking",
        "level",
        "grants",
        "write_own",
        "publish",
        "publish_own",
        "publish_chosen",
        "attempt",
        "drained",
        "going_now",
        "end_polls",
        "turn",
        "ready",
        "staged",
        "staged_unit",
        "tick",
        "close",
        "poll",
    ];
    for entry in table {
        let name = functions
            .iter()
            .find(|f| f.begin == entry)
            .unwrap()
            .name
            .clone();
        let name = name.rsplit("::").next().unwrap().to_string();
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        let mut segments = vec![Segment::new(
            At::new(0x8000_0000),
            Contents::Data(vec![0; 0x40_0000]),
        )];
        for h in elf.program_headers() {
            if h.kind != oer_analysis_elf::ProgramHeaderKind::Load || h.memory_size == 0 {
                continue;
            }
            let mut data = if h.file_size == 0 {
                vec![]
            } else {
                elf.segments()
                    .find(|s| s.address == h.address)
                    .unwrap()
                    .data
                    .to_vec()
            };
            data.truncate(h.file_size as usize);
            data.resize(h.memory_size as usize, 0);
            let c = if h.executable() {
                Contents::Code(data)
            } else if h.writable() {
                Contents::Data(data)
            } else {
                Contents::ReadOnly(data)
            };
            segments.push(Segment::new(At::new(h.address as u32), c));
        }
        let mut m = Machine::new(
            Memory::new(segments).unwrap(),
            At::new(entry),
            At::new(0xffff_fff0),
            RUNS,
        )
        .unwrap();
        for r in Reg::every() {
            if r != Reg::RA {
                m.registers_mut().set(r, 0);
            }
        }
        m.registers_mut().set(Reg::SP, 0x803f_fff0);
        let marked = std::rc::Rc::new(std::cell::Cell::new(None));
        let called = std::rc::Rc::new(std::cell::Cell::new(None));
        let mut port = Port {
            mark,
            marked: marked.clone(),
            called: called.clone(),
        };
        let mut w = Watcher {
            functions: &functions,
            symbolizer: &symbolizer,
            steps: &steps,
            places: HashMap::new(),
            stack: vec![],
            on: false,
            frames: 0,
            by_function: BTreeMap::new(),
            lines: BTreeMap::new(),
            line_sum: BTreeMap::new(),
            by_step: vec![0; steps.len()],
            runs: vec![0; steps.len()],
            last_steps: 0,
            engine: 0,
            other: 0,
            by_inline: BTreeMap::new(),
            pending: None,
            now: 0,
        };
        let mut total = 0_u64;
        let end = loop {
            match m.run_watched(&mut port, &mut Both(&mut w), 1) {
                End::Stopped {
                    stop: Stop::Budget, ..
                } => {
                    total += 1;
                    if total > 400_000_000 {
                        break "too long".into();
                    }
                }
                End::Returned { .. } => break String::new(),
                other => break format!("{other:x?}"),
            }
            if let Some(c) = called.take() {
                w.pending = Some(c);
            }
            match marked.take() {
                Some(1) => {
                    w.on = true;
                    w.last_steps = 0;
                }
                Some(2) => {
                    w.on = false;
                    w.frames += 1;
                    for (f, l) in std::mem::take(&mut w.lines) {
                        *w.line_sum.entry(f).or_default() += l.len() as u64;
                    }
                }
                _ => {}
            }
        };
        println!(
            "\n## {name}: {} frames, {} instructions in all {end}",
            w.frames, total
        );
        if !end.is_empty() {
            let i = functions.partition_point(|f| f.begin <= m.pc().get()) - 1;
            println!("at {}", functions[i].name);
            for f in w.stack.iter().rev().take(14) {
                println!("   {}", functions[f.function].name);
            }
            continue;
        }
        let n = w.frames as f64;
        let a = |x: u64| x as f64 / n;
        println!(
            "engine {:.0} a frame, port and network {:.0}, lines {:.0}",
            a(w.engine),
            a(w.other),
            w.line_sum.values().sum::<u64>() as f64 / n
        );
        for (i, s) in steps.iter().enumerate() {
            if w.by_step[i] != 0 {
                println!(
                    "  {s:16} {:8.0} a frame, {:5.1} runs, {:7.0} a run",
                    a(w.by_step[i]),
                    a(w.runs[i]),
                    w.by_step[i] as f64 / w.runs[i] as f64
                );
            }
        }
        let mut v: Vec<_> = w.by_function.iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(*x.1));
        for (f, k) in v.into_iter().take(14) {
            println!(
                "{:8.0} {:5.1} lines {:6} octets  {}",
                a(*k),
                a(w.line_sum[f]),
                functions[*f].size,
                short(&path(&functions[*f].name))
            );
            let mut of: Vec<_> = w.by_inline.iter().filter(|((g, _), _)| g == f).collect();
            of.sort_by_key(|x| std::cmp::Reverse(*x.1));
            for ((_, i), k) in of.into_iter().take(if a(*k) > 1500.0 { 12 } else { 0 }) {
                println!("              {:8.0} {i}", a(*k));
            }
        }
    }
}
