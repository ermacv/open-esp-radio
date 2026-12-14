//! The synthetic interrupt analyses the unit tests build, and the one the
//! linker's two-handler link test builds through `test_support`.

use super::code::CodePlacement;
use super::{
    Analysis, BTreeMap, BTreeSet, Class, Contract, HandlerCode, HartStack, InterruptStacks,
    LinkedStack,
};
use oer_tools_analysis_riscv_decode::{Address, Offset};
use oer_tools_image_stack::{Function, FunctionFacts, Resolutions, Stacks, TableEntry, TrapEntry};

pub(crate) fn contract() -> Contract {
    oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(crate::stack::contract::tracked_profile)
        .find_map(|profile| {
            let margin = crate::stack::contract::tracked_margin(&profile.facts.id);
            Contract::of(
                &profile,
                margin,
                oer_chips_family_facts::generate::Stage::Runtime,
            )
            .expect("the tracked roots")
        })
        .expect("a chip names an interrupt contract")
}

pub(crate) fn partial(partial: u32) -> InterruptStacks {
    let partial = Offset::new(partial);
    let bound = oer_tools_image_stack::Bound {
        root: Address::new(0),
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
        frame: Offset::new(0),
        bound,
    };
    InterruptStacks {
        resources: Box::new(crate::stack::budget::resources(0, Default::default())),
        // The size an image without a proof declares: 0x8000 above the
        // guard.
        allocations: BTreeMap::from([(
            0,
            LinkedStack {
                bottom: u64::from(contract().memory.sram.origin()),
                bytes: Offset::new(0x8000 + 4096),
                guard_bytes: Offset::new(4096),
                from_bound: false,
            },
        )]),
        expression_limited_functions: 0,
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
        image_refusals: Vec::new(),
        frames: BTreeMap::new(),
        level_writers: Vec::new(),
        handler_code: HandlerCode::default(),
        code_placement: CodePlacement::default(),
        panic_code: HandlerCode::default(),
        terminal_data: Vec::new(),
        contract: contract(),
        table: Vec::new(),
        misplaced: Vec::new(),
        hardware: Vec::new(),
        strict_data: Vec::new(),
    }
}

pub(crate) fn facts(
    address: Address<oer_tools_analysis_riscv_decode::Image>,
    size: oer_tools_analysis_riscv_decode::Offset,
) -> FunctionFacts {
    FunctionFacts {
        function: Function {
            address,
            size,
            names: Vec::new(),
            section: oer_tools_analysis_elf::SectionIndex::new(0),
        },
        frame: Some(Offset::new(0)),
        source: None,
        observed: Some(Offset::new(0)),
        complete: true,
        expression_limited: false,
        limit_events: [0; 2],
        terminal_recursive_callees: false,
        transfers: Vec::new(),
        code_facts: BTreeMap::new(),
        site_depths: BTreeMap::new(),
        call_arguments: BTreeMap::new(),
        table_bases: BTreeMap::new(),
        jump_tables: Vec::new(),
        unresolved_registers: BTreeMap::new(),
        level_drops: Vec::new(),
        trap_state_writes: Vec::new(),
        float_sites: Vec::new(),
        holes: Vec::new(),
        alternate_links: Vec::new(),
        alternate_return: None,
        keeps_sp: false,
        edges: Vec::new(),
    }
}

/// The first handler has the worst stack bound; the other is independent.
/// Used by the linker's compiler-driven relocation regression.
pub(crate) fn same_level_handler_placement(handlers: [Function; 2]) -> CodePlacement {
    let mut stacks = partial(0);
    let exception = stacks.contract.memory.sram.origin() + 0x1000;
    let mut functions = BTreeMap::from([(
        Address::new(exception),
        facts(Address::new(exception), Offset::new(4)),
    )]);
    for (index, handler) in handlers.iter().enumerate() {
        let mut value = facts(handler.address, handler.size);
        value.function = handler.clone();
        value.frame = Some(Offset::new(if index == 0 { 32 } else { 0 }));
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
        .bound_with(handlers[0].address, &resolutions)
        .expect("a bound");
    stacks.harts[0].levels = vec![level];
    stacks.harts[0].exception.bound = analysis
        .bound_with(Address::new(exception), &resolutions)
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
            entry: Address::new(exception),
            handler: Address::new(exception),
            frame: Offset::new(0),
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
    )
    .expect("the placement of two handlers")
}
