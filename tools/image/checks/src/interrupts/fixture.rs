//! The synthetic interrupt analyses the unit tests build, and the one the
//! linker's two-handler link test builds through `test_support`.

use super::code::CodePlacement;
use super::{
    Analysis, BTreeMap, BTreeSet, Class, Contract, HandlerCode, HartStack, InterruptStacks, LIMITS,
    Ledger, LinkedStack, WorkingMemory,
};
use oer_tools_image_stack::{Function, FunctionFacts, Resolutions, Stacks, TableEntry, TrapEntry};

pub(crate) fn contract() -> Contract {
    oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(crate::stack::contract::tracked_profile)
        .find_map(|profile| {
            let margin = crate::stack::contract::tracked_margin(&profile.facts.id);
            Contract::of(&profile, margin)
        })
        .expect("a chip names an interrupt contract")
}

pub(crate) fn ledger() -> Ledger<'static> {
    let memory = Box::leak(Box::new(
        WorkingMemory::new(LIMITS.working_memory_bytes).expect("the analysis' working memory"),
    ));
    Ledger::new(memory, &mut || Ok(())).expect("a ledger")
}

pub(crate) fn partial(partial: u64) -> InterruptStacks {
    let bound = oer_tools_image_stack::Bound {
        root: 0,
        bytes: None,
        partial,
        unresolved: Vec::new(),
        path: Vec::new(),
        level_drops: Vec::new(),
        assumptions: BTreeSet::new(),
        sites: BTreeMap::new(),
        reached: BTreeSet::new(),
        predecessors: Default::default(),
    };
    let level = oer_tools_image_stack::LevelStack {
        level: 0,
        bytes: None,
        partial,
        frame: 0,
        bound,
    };
    InterruptStacks {
        resources: Box::new(crate::stack::budget::resources(0, 0, Default::default())),
        // The size an image without a proof declares: 0x8000 above the
        // guard.
        allocations: BTreeMap::from([(
            0,
            LinkedStack {
                bottom: u64::from(contract().memory.sram.origin()),
                bytes: 0x8000 + 4096,
                guard_bytes: 4096,
                from_bound: false,
            },
        )]),
        expression_limited_functions: 0,
        witness_memory_peak: 0,
        traps: Default::default(),
        harts: vec![HartStack {
            core: 0,
            levels: Vec::new(),
            exception: level,
            exception_copies: 1,
            bytes: None,
            partial,
        }],
        summaries: BTreeSet::new(),
        handlers: Vec::new(),
        names: BTreeMap::new(),
        frames: BTreeMap::new(),
        level_writers: Vec::new(),
        handler_code: HandlerCode::default(),
        code_placement: CodePlacement::default(),
        panic_code: HandlerCode::default(),
        panic_hook_data: Vec::new(),
        contract: contract(),
        table: Vec::new(),
        misplaced: Vec::new(),
        exemptions: Vec::new(),
        hardware: Vec::new(),
        waived: Vec::new(),
        strict_data: Vec::new(),
    }
}

pub(crate) fn facts(address: u32, size: u32) -> FunctionFacts {
    FunctionFacts {
        function: Function {
            address,
            size,
            names: Vec::new(),
            section: 0,
        },
        frame: Some(0),
        source: None,
        observed: Some(0),
        complete: true,
        expression_limited: false,
        limit_events: [0; 2],
        terminal_recursive_callees: false,
        target_loads: BTreeMap::new(),
        open_exit_target_loads: BTreeMap::new(),
        load_bases: BTreeMap::new(),
        target_predecessors: BTreeMap::new(),
        transfers: Vec::new(),
        code_facts: BTreeMap::new(),
        site_depths: BTreeMap::new(),
        call_arguments: BTreeMap::new(),
        table_bases: BTreeMap::new(),
        unresolved_registers: BTreeMap::new(),
        level_drops: Vec::new(),
        float_sites: Vec::new(),
        holes: Vec::new(),
        alternate_links: Vec::new(),
        keeps_sp: false,
    }
}

/// The first handler has the worst stack bound; the other is independent.
/// Used by the linker's compiler-driven relocation regression.
pub(crate) fn same_level_handler_placement(handlers: [Function; 2]) -> CodePlacement {
    let mut stacks = partial(0);
    let exception = stacks.contract.memory.sram.origin() + 0x1000;
    let mut functions = BTreeMap::from([(exception, facts(exception, 4))]);
    for (index, handler) in handlers.iter().enumerate() {
        let mut value = facts(handler.address, handler.size);
        value.function = handler.clone();
        value.frame = Some(if index == 0 { 32 } else { 0 });
        functions.insert(handler.address, value);
    }
    let analysis = Analysis {
        traps: Default::default(),
        functions,
        code: Vec::new(),
        summaries: BTreeSet::new(),
    };
    let resolutions = Resolutions::new();
    let mut level = stacks.harts[0].exception.clone();
    level.level = 1;
    level.bound = analysis
        .bound_with(
            handlers[0].address,
            &resolutions,
            &mut ledger(),
            &mut || Ok(()),
        )
        .expect("a bound");
    stacks.harts[0].levels = vec![level];
    stacks.harts[0].exception.bound = analysis
        .bound_with(exception, &resolutions, &mut ledger(), &mut || Ok(()))
        .expect("a bound");
    let table: Vec<_> = handlers
        .iter()
        .enumerate()
        .map(|(index, handler)| TableEntry {
            kind: oer_tools_image_stack::Kind::Routed {
                source: index as u32,
                class: Class::Hardware,
            },
            line: 16 + index as u32,
            level: 1,
            core: 0,
            handler: Some(handler.address),
        })
        .collect();
    let inputs = Stacks {
        table: &table,
        cores: &[0],
        vectors: &[],
        exception: TrapEntry {
            entry: exception,
            handler: exception,
            frame: 0,
        },
        exception_copies: 1,
        resolutions: &resolutions,
    };
    CodePlacement::of(
        &analysis,
        &handlers,
        &stacks.harts,
        &inputs,
        BTreeSet::new(),
        &stacks.contract.memory,
        &mut ledger(),
        &mut || Ok(()),
    )
    .expect("the placement of two handlers")
}
