//! Makes an app's state something the browser can read out of one running
//! copy of the app and write into another, so that an app started on quickly
//! compiled code can be moved to better code while it runs (see
//! docs/starting-fast.md).
//!
//! [`movable`] adds to an app's component. Every module's memory and
//! changing globals are exported, and one more module is given them, with
//! these functions, which the component exports:
//!
//! | Function | What it does |
//! | --- | --- |
//! | [`READ`]`: func() -> list<u8>` | All of the memory, where it lies. The list's own address and length have to lie in the memory too, so its first 8 bytes are set aside first. |
//! | [`WRITE`]`: func(list<u8>)` | Grows the memory to the list's size and has the list written straight over it. |
//! | [`GET`]`: func(u32) -> u64` | A global's bits. Past the last global: the 8 bytes [`READ`] set aside. |
//! | [`SET`]`: func(u32, u64)` | The other way. |
//! | [`OPEN`]`: func(u32)` | Opens standard output (0) or standard error (1) once more. An app knows an open stream by a number that the runtime keeps, outside the app's memory; streams opened in the same order get the same numbers. |
//! | [`PREPARE`]`: func(u32)` | Grows the memory to this many bytes and touches every page of it, so that the machine has given it out before the app waits for it. What the memory held is lost. |
//!
//! The app cannot reach any of this: only the browser calls what a component
//! exports. An app that has exports of these names itself cannot be compiled
//! with them added, and runs as it came.
//!
//! Between two calls into an app that is all the state there is, as long as
//! the app never changes its tables, its reference globals or which of its
//! segments are dropped. An app that could is refused, and so is anything
//! else this has no way to carry over.

use std::collections::HashMap;

use wasm_encoder::reencode::{Reencode, RoundtripReencoder};
use wasm_encoder::{
    Alias, CanonicalFunctionSection, CanonicalOption, CodeSection, Component,
    ComponentAliasSection, ComponentExportKind, ComponentExportSection, ComponentSectionId,
    ComponentTypeSection, ComponentValType, ConstExpr, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, GlobalSection, GlobalType, ImportSection, InstanceSection, Module,
    ModuleArg, ModuleSection, PrimitiveValType, RawSection, TypeSection, ValType,
};
use wasmparser::{
    CanonicalFunction, ComponentAlias, ComponentExternalKind, ComponentOuterAliasKind,
    ExternalKind, Instance, Operator, Parser, Payload,
};

pub const READ: &str = "cambrian-read";
pub const WRITE: &str = "cambrian-write";
pub const GET: &str = "cambrian-get";
pub const SET: &str = "cambrian-set";

pub const OPEN: &str = "cambrian-open";
pub const PREPARE: &str = "cambrian-prepare";

/// The most changing globals an app may have. A language's compiler makes
/// one to three.
const MAX_GLOBALS: usize = 64;

const CUT_SHORT: &str = "it is cut short";

const MEMORY: &str = "cambrian-memory";

/// Where each output stream comes from, and the function that opens it.
const STREAMS: [(&str, &str); 2] = [
    ("wasi:cli/stdout@0.2.", "get-stdout"),
    ("wasi:cli/stderr@0.2.", "get-stderr"),
];

/// What of a module there is to carry over.
struct Held {
    /// The module's bytes, with its state exported.
    module: Vec<u8>,
    memory: Option<wasmparser::MemoryType>,
    globals: Vec<(String, wasmparser::GlobalType)>,
}

/// How many of each thing the component has so far.
#[derive(Default)]
struct Counts {
    modules: u32,
    core_instances: u32,
    core_funcs: u32,
    core_memories: u32,
    types: u32,
    funcs: u32,
    instances: u32,
    /// The instances that give out standard output and standard error.
    streams: [Option<u32>; 2],
}

impl Counts {
    fn item(&mut self, kind: ComponentExternalKind) -> Result<(), String> {
        match kind {
            ComponentExternalKind::Func => self.funcs += 1,
            ComponentExternalKind::Type => self.types += 1,
            ComponentExternalKind::Instance => self.instances += 1,
            other => return Err(format!("it passes on a {other:?}")),
        }
        Ok(())
    }
}

/// The app with its state opened up, and how many globals that has. An
/// error says what about the app cannot be carried over.
pub fn movable(app: &[u8]) -> Result<(Vec<u8>, u32), String> {
    let bad = |error: wasmparser::BinaryReaderError| error.to_string();
    let mut out = Component::new();
    let mut counts = Counts::default();
    let mut held: Vec<Held> = Vec::new();
    // Which instance is made from which module.
    let mut made: HashMap<u32, u32> = HashMap::new();
    let mut payloads = Parser::new(0).parse_all(app);
    // How many components deep: what is nested has its own numbering.
    let mut depth = 0;
    while let Some(payload) = payloads.next() {
        let payload = payload.map_err(bad)?;
        if let Payload::ModuleSection {
            unchecked_range, ..
        } = &payload
        {
            if depth > 0 {
                return Err("a component in it has modules".into());
            }
            let range = unchecked_range.start as usize..unchecked_range.end as usize;
            // Nothing has checked that the app is as long as it says.
            let opened = open(app.get(range).ok_or(CUT_SHORT)?)?;
            // What was just read whole is passed over here.
            for inner in payloads.by_ref() {
                if matches!(inner.map_err(bad)?, Payload::End(_)) {
                    break;
                }
            }
            out.section(&RawSection {
                id: ComponentSectionId::CoreModule as u8,
                data: &opened.module,
            });
            held.push(opened);
            counts.modules += 1;
            continue;
        }
        if depth == 0
            && let Some((id, range)) = payload.as_section()
        {
            out.section(&RawSection {
                id,
                data: app
                    .get(range.start as usize..range.end as usize)
                    .ok_or(CUT_SHORT)?,
            });
        }
        match payload {
            Payload::ComponentSection { .. } => {
                depth += 1;
                continue;
            }
            Payload::End(_) if depth > 0 => {
                depth -= 1;
                continue;
            }
            // A module may reach a component in this one from outside it.
            // What that component makes of it is out of the mover's reach.
            Payload::InstanceSection(reader) if depth > 0 => {
                for instance in reader {
                    if matches!(instance.map_err(bad)?, Instance::Instantiate { .. }) {
                        return Err("a component in it has modules".into());
                    }
                }
            }
            _ if depth > 0 => continue,
            Payload::InstanceSection(reader) => {
                for instance in reader {
                    if let Instance::Instantiate { module_index, .. } = instance.map_err(bad)?
                        && made.insert(module_index, counts.core_instances).is_some()
                    {
                        return Err("it uses a module twice".into());
                    }
                    counts.core_instances += 1;
                }
            }
            Payload::ComponentAliasSection(reader) => {
                for alias in reader {
                    match alias.map_err(bad)? {
                        ComponentAlias::CoreInstanceExport { kind, .. } => match kind {
                            ExternalKind::Func | ExternalKind::FuncExact => counts.core_funcs += 1,
                            ExternalKind::Memory => counts.core_memories += 1,
                            _ => {}
                        },
                        ComponentAlias::InstanceExport { kind, .. } => counts.item(kind)?,
                        ComponentAlias::Outer { kind, .. } => match kind {
                            ComponentOuterAliasKind::Type => counts.types += 1,
                            ComponentOuterAliasKind::CoreType => {}
                            _ => return Err("it takes a part from outside it".into()),
                        },
                    }
                }
            }
            Payload::ComponentCanonicalSection(reader) => {
                for function in reader {
                    match function.map_err(bad)? {
                        CanonicalFunction::Lift { .. } => counts.funcs += 1,
                        CanonicalFunction::Lower { .. }
                        | CanonicalFunction::ResourceDrop { .. } => counts.core_funcs += 1,
                        // The others have the runtime hold something for
                        // the app: resources of its own, tasks, streams.
                        _ => return Err("the runtime holds more for it than its memory".into()),
                    }
                }
            }
            Payload::ComponentImportSection(reader) => {
                for import in reader {
                    let import = import.map_err(bad)?;
                    for (stream, (interface, _)) in STREAMS.iter().enumerate() {
                        if import.name.name.starts_with(interface) {
                            counts.streams[stream] = Some(counts.instances);
                        }
                    }
                    counts.item(import.ty.kind())?;
                }
            }
            Payload::ComponentExportSection(reader) => {
                for export in reader {
                    counts.item(export.map_err(bad)?.kind)?;
                }
            }
            Payload::ComponentInstanceSection(reader) => counts.instances += reader.count(),
            Payload::ComponentTypeSection(reader) => counts.types += reader.count(),
            Payload::ComponentStartSection { .. } => return Err("it has a start of its own".into()),
            _ => {}
        }
    }
    let globals = add_mover(&mut out, &counts, &held, &made)?;
    Ok((out.finish(), globals))
}

/// Exports a module's state, or says why it cannot be carried over.
fn open(module: &[u8]) -> Result<Held, String> {
    let bad = |error: wasmparser::BinaryReaderError| error.to_string();
    let mut memory = None;
    let mut globals = Vec::new();
    let (mut imported_globals, mut imported_memories) = (0, 0);
    let mut exports = ExportSection::new();
    // Each section as it is but the exports, which are made again.
    let mut sections: Vec<(u8, std::ops::Range<usize>)> = Vec::new();
    for payload in Parser::new(0).parse_all(module) {
        let payload = payload.map_err(bad)?;
        if let Some((id, range)) = payload.as_section() {
            sections.push((id, range.start as usize..range.end as usize));
        }
        match payload {
            Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    match import.map_err(bad)?.ty {
                        wasmparser::TypeRef::Global(_) => imported_globals += 1,
                        wasmparser::TypeRef::Memory(_) => imported_memories += 1,
                        _ => {}
                    }
                }
            }
            Payload::MemorySection(reader) => {
                for ty in reader {
                    let ty = ty.map_err(bad)?;
                    if ty.memory64 || ty.shared || ty.page_size_log2.is_some() {
                        return Err("its memory is of an unusual kind".into());
                    }
                    // Reading begins with the first bytes, which have to be there.
                    if ty.initial == 0 {
                        return Err("its memory starts out empty".into());
                    }
                    if memory.replace(ty).is_some() {
                        return Err("a module in it has two memories".into());
                    }
                }
            }
            Payload::GlobalSection(reader) => {
                for (index, global) in reader.into_iter().enumerate() {
                    let ty = global.map_err(bad)?.ty;
                    if !ty.mutable {
                        continue;
                    }
                    use wasmparser::ValType::{F32, F64, I32, I64};
                    if !matches!(ty.content_type, I32 | I64 | F32 | F64) {
                        return Err("a global in it is of an unusual kind".into());
                    }
                    let name = format!("cambrian-global-{}", globals.len());
                    exports.export(&name, ExportKind::Global, imported_globals + index as u32);
                    globals.push((name, ty));
                }
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export.map_err(bad)?;
                    let kind = RoundtripReencoder
                        .export_kind(export.kind)
                        .map_err(|error| error.to_string())?;
                    exports.export(export.name, kind, export.index);
                }
            }
            Payload::CodeSectionEntry(body) => {
                let mut operators = body.get_operators_reader().map_err(bad)?;
                while !operators.eof() {
                    match operators.read().map_err(bad)? {
                        Operator::TableSet { .. }
                        | Operator::TableGrow { .. }
                        | Operator::TableFill { .. }
                        | Operator::TableCopy { .. }
                        | Operator::TableInit { .. }
                        | Operator::ElemDrop { .. } => {
                            return Err("it changes its tables".into());
                        }
                        Operator::DataDrop { .. } => {
                            return Err("it drops its data segments".into());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if memory.is_some() {
        exports.export(MEMORY, ExportKind::Memory, imported_memories);
    }
    const EXPORT: u8 = 7;
    // The sections that have to come before the exports.
    let before = |id: u8| matches!(id, 1..=6 | 13);
    let place = sections
        .iter()
        .rposition(|(id, _)| before(*id))
        .map_or(0, |last| last + 1);
    let mut out = Module::new();
    for (at, (id, range)) in sections.iter().enumerate() {
        if at == place {
            out.section(&exports);
        }
        if *id != EXPORT {
            out.section(&RawSection {
                id: *id,
                data: module.get(range.clone()).ok_or(CUT_SHORT)?,
            });
        }
    }
    if place == sections.len() {
        out.section(&exports);
    }
    Ok(Held {
        module: out.finish(),
        memory,
        globals,
    })
}

/// Adds the module that reads and writes the state, and exports what it does.
fn add_mover(
    out: &mut Component,
    counts: &Counts,
    held: &[Held],
    made: &HashMap<u32, u32>,
) -> Result<u32, String> {
    // The functions that open streams, as the mover can call them.
    let streams: Vec<(usize, u32)> = (0..STREAMS.len())
        .filter_map(|stream| Some((stream, counts.streams[stream]?)))
        .collect();
    let opens = streams.len() as u32;
    let mut aliases = ComponentAliasSection::new();
    let mut lowers = CanonicalFunctionSection::new();
    for (at, (stream, instance)) in streams.iter().enumerate() {
        aliases.alias(Alias::InstanceExport {
            instance: *instance,
            kind: ComponentExportKind::Func,
            name: STREAMS[*stream].1,
        });
        lowers.lower(counts.funcs + at as u32, []);
    }
    if opens > 0 {
        out.section(&aliases).section(&lowers);
    }
    let (funcs, core_funcs) = (counts.funcs + opens, counts.core_funcs + opens);

    let mut imports = ImportSection::new();
    // Of the type `func() -> i32`, which is the first.
    for (stream, _) in &streams {
        imports.import("streams", STREAMS[*stream].1, EntityType::Function(0));
    }
    let mut arguments: Vec<(String, u32)> = Vec::new();
    let mut globals: Vec<wasmparser::ValType> = Vec::new();
    let mut memory = None;
    for (index, module) in held.iter().enumerate() {
        let Some(&instance) = made.get(&(index as u32)) else {
            continue;
        };
        let name = instance.to_string();
        for (global, ty) in &module.globals {
            let ty = RoundtripReencoder
                .global_type(*ty)
                .map_err(|error| error.to_string())?;
            imports.import(&name, global, ty);
        }
        globals.extend(module.globals.iter().map(|(_, ty)| ty.content_type));
        if let Some(ty) = module.memory {
            if memory.replace(instance).is_some() {
                return Err("it has two memories".into());
            }
            let ty = RoundtripReencoder
                .memory_type(ty)
                .map_err(|error| error.to_string())?;
            imports.import(&name, MEMORY, EntityType::Memory(ty));
        }
        arguments.push((name, instance));
    }
    // Each is looked for among all of them, twice, while the app waits.
    if globals.len() > MAX_GLOBALS {
        return Err("it has too many globals".into());
    }
    let memory = memory.ok_or("it has no memory")?;
    let count = globals.len() as u32;
    // The mover's one global: the 8 bytes set aside.
    let aside = count;

    let (i32, i64) = (ValType::I32, ValType::I64);
    let mut types = TypeSection::new();
    types.ty().function([], [i32]);
    types.ty().function([i32, i32], []);
    types.ty().function([i32, i32, i32, i32], [i32]);
    types.ty().function([i32], [i64]);
    types.ty().function([i32, i64], []);
    types.ty().function([i32], []);
    let mut functions = FunctionSection::new();
    for ty in [0, 1, 2, 3, 4, 5, 5] {
        functions.function(ty);
    }
    let mut own = GlobalSection::new();
    own.global(
        GlobalType {
            val_type: i64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i64_const(0),
    );
    let at = |align| wasm_encoder::MemArg {
        offset: 0,
        align,
        target: wasm_encoder::MemArgTarget::Memory(0),
        ordering: None,
    };
    let mut code = CodeSection::new();

    // read: the list begins at 0, and so does what says where it begins.
    let mut read = Function::new([]);
    read.instructions()
        .i32_const(0)
        .i64_load(at(3))
        .global_set(aside)
        .i32_const(0)
        .memory_size(0)
        .i64_extend_i32_u()
        .i64_const(16 + 32)
        .i64_shl()
        .i64_store(at(3))
        .i32_const(0)
        .end();
    code.function(&read);

    // write: by the time it is called, the list is where it belongs.
    let mut write = Function::new([]);
    write.instructions().end();
    code.function(&write);

    // room: where a list of the size in the last argument is to go.
    let mut room = Function::new([(1, i32)]);
    room.instructions()
        .local_get(3)
        .i32_const(16)
        .i32_shr_u()
        .memory_size(0)
        .i32_sub()
        .local_tee(4)
        .i32_const(0)
        .i32_gt_s()
        .if_(wasm_encoder::BlockType::Empty)
        .local_get(4)
        .memory_grow(0)
        .i32_const(-1)
        .i32_eq()
        .if_(wasm_encoder::BlockType::Empty)
        .unreachable()
        .end()
        .end()
        .i32_const(0)
        .end();
    code.function(&room);

    let mut get = Function::new([]);
    let mut set = Function::new([]);
    for (index, ty) in globals.iter().enumerate() {
        let index = index as u32;
        for function in [&mut get, &mut set] {
            function
                .instructions()
                .local_get(0)
                .i32_const(index as i32)
                .i32_eq()
                .if_(wasm_encoder::BlockType::Empty);
        }
        let mut get = get.instructions();
        get.global_get(index);
        let mut set = set.instructions();
        set.local_get(1);
        match ty {
            wasmparser::ValType::I32 => {
                get.i64_extend_i32_u();
                set.i32_wrap_i64();
            }
            wasmparser::ValType::F32 => {
                get.i32_reinterpret_f32().i64_extend_i32_u();
                set.i32_wrap_i64().f32_reinterpret_i32();
            }
            wasmparser::ValType::F64 => {
                get.i64_reinterpret_f64();
                set.f64_reinterpret_i64();
            }
            _ => {}
        }
        get.return_().end();
        set.global_set(index).return_().end();
    }
    get.instructions().global_get(aside).end();
    set.instructions()
        .i32_const(0)
        .local_get(1)
        .i64_store(at(3))
        .end();
    code.function(&get);
    code.function(&set);

    let mut open = Function::new([]);
    for (at, (stream, _)) in streams.iter().enumerate() {
        open.instructions()
            .local_get(0)
            .i32_const(*stream as i32)
            .i32_eq()
            .if_(wasm_encoder::BlockType::Empty)
            .call(at as u32)
            .drop()
            .return_()
            .end();
    }
    open.instructions().unreachable().end();
    code.function(&open);

    let mut prepare = Function::new([]);
    prepare
        .instructions()
        .i32_const(0)
        .i32_const(0)
        .i32_const(1)
        .local_get(0)
        .call(opens + 2)
        .drop()
        .loop_(wasm_encoder::BlockType::Empty)
        .local_get(0)
        .if_(wasm_encoder::BlockType::Empty)
        .local_get(0)
        .i32_const(4096)
        .i32_sub()
        .local_tee(0)
        .i32_const(0)
        .i32_store8(at(0))
        .br(1)
        .end()
        .end()
        .end();
    code.function(&prepare);

    let names = [READ, WRITE, "room", GET, SET, OPEN, PREPARE];
    let mut exports = ExportSection::new();
    for (index, name) in names.iter().enumerate() {
        exports.export(name, ExportKind::Func, opens + index as u32);
    }
    let mut module = Module::new();
    module
        .section(&types)
        .section(&imports)
        .section(&functions)
        .section(&own)
        .section(&exports)
        .section(&code);
    out.section(&ModuleSection(&module));

    let mut instances = InstanceSection::new();
    let given = (0..opens).zip(&streams).map(|(at, (stream, _))| {
        let func = counts.core_funcs + at;
        (STREAMS[*stream].1, ExportKind::Func, func)
    });
    instances.export_items(given);
    arguments.push(("streams".into(), counts.core_instances));
    instances.instantiate(
        counts.modules,
        arguments
            .iter()
            .map(|(name, instance)| (name.as_str(), ModuleArg::Instance(*instance))),
    );
    out.section(&instances);

    let mut aliases = ComponentAliasSection::new();
    for name in names {
        aliases.alias(Alias::CoreInstanceExport {
            instance: counts.core_instances + 1,
            kind: ExportKind::Func,
            name,
        });
    }
    aliases.alias(Alias::CoreInstanceExport {
        instance: memory,
        kind: ExportKind::Memory,
        name: MEMORY,
    });
    out.section(&aliases);

    let (u32_, u64_) = (
        ComponentValType::Primitive(PrimitiveValType::U32),
        ComponentValType::Primitive(PrimitiveValType::U64),
    );
    let none: [(&str, ComponentValType); 0] = [];
    let list = ComponentValType::Type(counts.types);
    let mut types = ComponentTypeSection::new();
    types
        .defined_type()
        .list(ComponentValType::Primitive(PrimitiveValType::U8));
    types.function().params(none).result(Some(list));
    types.function().params([("state", list)]).result(None);
    types.function().params([("at", u32_)]).result(Some(u64_));
    types
        .function()
        .params([("at", u32_), ("bits", u64_)])
        .result(None);
    types.function().params([("stream", u32_)]).result(None);
    out.section(&types);

    let at = CanonicalOption::Memory(counts.core_memories);
    let room = CanonicalOption::Realloc(core_funcs + 2);
    let mut lifts = CanonicalFunctionSection::new();
    lifts.lift(core_funcs, counts.types + 1, [at]);
    lifts.lift(core_funcs + 1, counts.types + 2, [at, room]);
    lifts.lift(core_funcs + 3, counts.types + 3, []);
    lifts.lift(core_funcs + 4, counts.types + 4, []);
    lifts.lift(core_funcs + 5, counts.types + 5, []);
    lifts.lift(core_funcs + 6, counts.types + 5, []);
    out.section(&lifts);

    let mut exports = ComponentExportSection::new();
    for (index, name) in [READ, WRITE, GET, SET, OPEN, PREPARE]
        .into_iter()
        .enumerate()
    {
        let index = funcs + index as u32;
        exports.export(name, ComponentExportKind::Func, index, None);
    }
    out.section(&exports);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_encoder::{
        ElementSection, MemorySection, MemoryType, RefType, TableSection, TableType,
    };

    /// A component of one module, which has a table, a memory of `pages`
    /// and a function that does what `body` adds to it.
    fn component(pages: u64, body: impl FnOnce(&mut Function)) -> Vec<u8> {
        component_with(pages, 0, body).finish()
    }

    /// The same, with `count` changing globals, and not finished.
    fn component_with(pages: u64, count: u32, body: impl FnOnce(&mut Function)) -> Component {
        let mut globals = GlobalSection::new();
        for _ in 0..count {
            let ty = GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            };
            globals.global(ty, &ConstExpr::i32_const(0));
        }
        let mut types = TypeSection::new();
        types.ty().function([], []);
        let mut functions = FunctionSection::new();
        functions.function(0);
        let mut tables = TableSection::new();
        tables.table(TableType {
            element_type: RefType::FUNCREF,
            table64: false,
            minimum: 1,
            maximum: None,
            shared: false,
        });
        let mut memories = MemorySection::new();
        memories.memory(MemoryType {
            minimum: pages,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        });
        let mut function = Function::new([]);
        body(&mut function);
        function.instructions().end();
        let mut code = CodeSection::new();
        code.function(&function);
        let mut module = Module::new();
        module
            .section(&types)
            .section(&functions)
            .section(&tables)
            .section(&memories)
            .section(&globals)
            .section(&ElementSection::new())
            .section(&code);
        let mut instances = InstanceSection::new();
        instances.instantiate::<Vec<(&str, ModuleArg)>, &str>(0, Vec::new());
        let mut component = Component::new();
        component
            .section(&ModuleSection(&module))
            .section(&instances);
        component
    }

    #[test]
    fn says_what_about_an_app_cannot_be_carried_over() {
        let (opened, globals) = movable(&component(1, |_| {})).unwrap();
        assert_eq!(globals, 0);
        wasmparser::Validator::new().validate_all(&opened).unwrap();

        let changes_tables = component(1, |body| {
            body.instructions()
                .ref_null(wasm_encoder::HeapType::FUNC)
                .i32_const(1)
                .table_grow(0)
                .drop();
        });
        assert_eq!(
            movable(&changes_tables).unwrap_err(),
            "it changes its tables"
        );
        assert_eq!(
            movable(&component(0, |_| {})).unwrap_err(),
            "its memory starts out empty"
        );
        let most = component_with(1, MAX_GLOBALS as u32, |_| {}).finish();
        assert_eq!(movable(&most).unwrap().1, MAX_GLOBALS as u32);
        let more = component_with(1, MAX_GLOBALS as u32 + 1, |_| {}).finish();
        assert_eq!(movable(&more).unwrap_err(), "it has too many globals");

        // A component in it that makes an instance of the app's own module.
        let mut inner = Component::new();
        let mut aliases = ComponentAliasSection::new();
        aliases.alias(Alias::Outer {
            kind: wasm_encoder::ComponentOuterAliasKind::CoreModule,
            count: 1,
            index: 0,
        });
        let mut instances = InstanceSection::new();
        instances.instantiate::<Vec<(&str, ModuleArg)>, &str>(0, Vec::new());
        inner.section(&aliases).section(&instances);
        let mut outer = component_with(1, 0, |_| {});
        outer.section(&wasm_encoder::NestedComponentSection(&inner));
        let outer = outer.finish();
        wasmparser::Validator::new().validate_all(&outer).unwrap();
        assert_eq!(
            movable(&outer).unwrap_err(),
            "a component in it has modules"
        );
        assert!(movable(b"not an app").is_err());
        assert!(movable(&Module::new().finish()).is_err());
    }

    /// Nothing has looked at an app before this does.
    #[test]
    fn what_is_cut_short_or_damaged_is_refused_or_passed_on_but_never_a_crash() {
        let whole = component(1, |_| {});
        for end in 0..whole.len() {
            let _ = movable(&whole[..end]);
        }
        for at in 0..whole.len() {
            for value in [0, 1, 7, 0x7f, 0x80, 0xff] {
                let mut damaged = whole.clone();
                damaged[at] = value;
                let _ = movable(&damaged);
            }
        }
    }
}
