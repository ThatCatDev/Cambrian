//! What an app says about its own code: the names of its functions and
//! which line of which file each instruction came from.
//!
//! Read from one WebAssembly module of the app: the name section, and the
//! line table of its debug information if it was built with any. The
//! debugger uses them to put a breakpoint on a function or a line and to
//! step a line at a time.
//!
//! Places in code are offsets into the module's bytes, which is what
//! Wasmtime calls a module's program counter. Debug information counts
//! from the start of the code section instead, so its addresses are moved
//! by that much as they are read.
//!
//! All of it comes from the app, so none of it is trusted: what cannot be
//! read is left out, and how much is kept is bounded.

use std::collections::HashMap;

use gimli::{EndianSlice, LittleEndian};
use wasmparser::{KnownCustom, Name, Parser, Payload, TypeRef};

/// The most functions and line-table rows kept for a module.
const MAX_FUNCTIONS: usize = 200_000;
const MAX_ROWS: usize = 4_000_000;
/// How far past a line without code a breakpoint may land.
const LINES_AHEAD: u32 = 10;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Function {
    /// As its language wrote it.
    pub name: String,
    /// Where its first instruction is.
    pub entry: u32,
    /// The bytes of the module its body takes up.
    pub start: u32,
    pub end: u32,
}

/// One row of the line table: from `pc` on, the code is from this line.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    pc: u32,
    file: u32,
    /// Zero where a run of code ends, or the line is not known.
    line: u32,
}

#[derive(Debug, Default)]
pub(crate) struct Symbols {
    /// In the order of their code.
    functions: Vec<Function>,
    /// In the order of their code.
    rows: Vec<Row>,
    files: Vec<String>,
}

/// A file and line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Line {
    pub file: u32,
    pub line: u32,
}

impl Symbols {
    /// Reads what `module`, the bytes of a WebAssembly module, says.
    pub fn read(module: &[u8]) -> Self {
        let mut symbols = Self::default();
        let mut names: HashMap<u32, String> = HashMap::new();
        let mut sections: HashMap<&str, &[u8]> = HashMap::new();
        let mut imported = 0u32;
        let mut code_start = 0u32;
        let mut bodies: Vec<(u32, u32, u32)> = Vec::new();
        for payload in Parser::new(0).parse_all(module) {
            let Ok(payload) = payload else { break };
            match payload {
                Payload::ImportSection(imports) => {
                    for import in imports.into_imports().flatten() {
                        if matches!(import.ty, TypeRef::Func(_) | TypeRef::FuncExact(_)) {
                            imported += 1;
                        }
                    }
                }
                Payload::CodeSectionStart {
                    unchecked_range, ..
                } => code_start = unchecked_range.start as u32,
                Payload::CodeSectionEntry(body) if bodies.len() < MAX_FUNCTIONS => {
                    let range = body.range();
                    let entry = body
                        .get_operators_reader()
                        .map_or(range.start, |reader| reader.original_position());
                    bodies.push((entry as u32, range.start as u32, range.end as u32));
                }
                Payload::CustomSection(section) => {
                    if section.name().starts_with(".debug_") {
                        sections.insert(section.name(), section.data());
                    }
                    if let KnownCustom::Name(reader) = section.as_known() {
                        for name in reader.into_iter().flatten() {
                            let Name::Function(map) = name else { continue };
                            for naming in map.into_iter().flatten() {
                                if names.len() < MAX_FUNCTIONS {
                                    names.insert(naming.index, naming.name.to_owned());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for (ordinal, (entry, start, end)) in bodies.into_iter().enumerate() {
            let index = imported + ordinal as u32;
            let name = match names.get(&index) {
                // Without the hash Rust adds.
                Some(name) => format!("{:#}", rustc_demangle::demangle(name)),
                None => format!("function {index}"),
            };
            symbols.functions.push(Function {
                name,
                entry,
                start,
                end,
            });
        }
        // The line table is best effort: an app need not have one.
        let _ = symbols.read_lines(&sections, code_start);
        symbols
    }

    fn read_lines(
        &mut self,
        sections: &HashMap<&str, &[u8]>,
        code_start: u32,
    ) -> gimli::Result<()> {
        let dwarf = gimli::Dwarf::load(|id| -> gimli::Result<_> {
            let data = sections.get(id.name()).copied().unwrap_or_default();
            Ok(EndianSlice::new(data, LittleEndian))
        })?;
        let mut file_numbers: HashMap<String, u32> = HashMap::new();
        let mut units = dwarf.units();
        while let Some(header) = units.next()? {
            let Ok(unit) = dwarf.unit(header) else {
                continue;
            };
            let Some(program) = unit.line_program.clone() else {
                continue;
            };
            // Which of this unit's files is which of ours.
            let mut known: HashMap<u64, u32> = HashMap::new();
            let mut rows = program.rows();
            while let Ok(Some((header, row))) = rows.next_row() {
                if self.rows.len() >= MAX_ROWS {
                    return Ok(());
                }
                let Some(pc) = u32::try_from(row.address())
                    .ok()
                    .and_then(|address| address.checked_add(code_start))
                else {
                    continue;
                };
                let line = match (row.end_sequence(), row.line()) {
                    (false, Some(line)) => u32::try_from(line.get()).unwrap_or(0),
                    _ => 0,
                };
                let index = row.file_index();
                let file = match known.get(&index) {
                    Some(file) => *file,
                    None => {
                        let path = row
                            .file(header)
                            .and_then(|file| {
                                let mut path = String::new();
                                // An app built on Windows has its own slashes.
                                let slashed = |path: &str| path.replace('\\', "/");
                                if let Some(directory) = file.directory(header) {
                                    let directory = dwarf.attr_string(&unit, directory).ok()?;
                                    path.push_str(&slashed(&directory.to_string_lossy()));
                                }
                                let name = dwarf.attr_string(&unit, file.path_name()).ok()?;
                                let name = slashed(&name.to_string_lossy());
                                // A name that is a whole path stands alone.
                                match is_whole(&name) || path.is_empty() {
                                    true => path = name,
                                    false => {
                                        path.push('/');
                                        path.push_str(&name);
                                    }
                                }
                                // What is not under the folder the unit
                                // was compiled in is said from there.
                                if !is_whole(&path)
                                    && let Some(home) = &unit.comp_dir
                                {
                                    path = format!("{}/{path}", slashed(&home.to_string_lossy()));
                                }
                                Some(path)
                            })
                            .unwrap_or_default();
                        let next = file_numbers.len() as u32;
                        let file = *file_numbers.entry(path).or_insert(next);
                        known.insert(index, file);
                        file
                    }
                };
                self.rows.push(Row { pc, file, line });
            }
        }
        let mut files = vec![String::new(); file_numbers.len()];
        for (path, number) in file_numbers {
            files[number as usize] = path;
        }
        self.files = files;
        // Code that was left out of the app still has rows, at addresses
        // that mean nothing: only rows inside a function are kept.
        let functions = &self.functions;
        let inside = |pc: u32| {
            let after = functions.partition_point(|function| function.start <= pc);
            after > 0 && pc <= functions[after - 1].end
        };
        self.rows.retain(|row| inside(row.pc));
        // Where a run ends and the next begins at once, the beginning
        // is what holds from there.
        self.rows.sort_by_key(|row| (row.pc, row.line != 0));
        Ok(())
    }

    /// Whether the app said which lines its code came from.
    pub fn has_lines(&self) -> bool {
        !self.rows.is_empty()
    }

    /// The function the code at `pc` is in.
    pub fn function_at(&self, pc: u32) -> Option<&Function> {
        let after = self
            .functions
            .partition_point(|function| function.start <= pc);
        let function = self.functions.get(after.checked_sub(1)?)?;
        (pc < function.end).then_some(function)
    }

    /// The line the code at `pc` came from.
    pub fn line_at(&self, pc: u32) -> Option<Line> {
        let after = self.rows.partition_point(|row| row.pc <= pc);
        let row = self.rows.get(after.checked_sub(1)?)?;
        (row.line != 0).then_some(Line {
            file: row.file,
            line: row.line,
        })
    }

    /// A file's path as the app's build wrote it.
    pub fn file(&self, file: u32) -> &str {
        self.files.get(file as usize).map_or("", String::as_str)
    }

    /// The functions called `name`: by their whole name, or by the end of
    /// it after a `::`, so that `share` finds `app::share`.
    pub fn functions_named(&self, name: &str) -> Vec<&Function> {
        let ending = format!("::{name}");
        self.functions
            .iter()
            .filter(|function| function.name == name || function.name.ends_with(&ending))
            .collect()
    }

    /// Where the code of line `line` of a file begins, once for each
    /// function that has some, and the line that was found: the one asked
    /// for, or the next one with code if it has none. The file is named by
    /// the end of its path, from any `/` on: `lib.rs`, `src/lib.rs`.
    pub fn places_of_line(&self, file: &str, line: u32) -> (Vec<u32>, u32) {
        let file = file.replace('\\', "/");
        let ending = format!("/{file}");
        let wanted: Vec<u32> = (0..self.files.len() as u32)
            .filter(|number| {
                let path = self.file(*number);
                path == file || path.ends_with(&ending)
            })
            .collect();
        if wanted.is_empty() {
            return (Vec::new(), line);
        }
        let within = |row: &&Row| {
            wanted.contains(&row.file)
                && (line..=line.saturating_add(LINES_AHEAD)).contains(&row.line)
        };
        let Some(found) = self.rows.iter().filter(within).map(|row| row.line).min() else {
            return (Vec::new(), line);
        };
        // The first of it in each function.
        let mut places: Vec<u32> = Vec::new();
        let mut last_function = None;
        for row in &self.rows {
            if row.line != found || !wanted.contains(&row.file) {
                continue;
            }
            let function = self.function_at(row.pc).map(|function| function.start);
            if function != last_function {
                last_function = function;
                places.push(row.pc);
            }
        }
        (places, found)
    }
}

/// Whether a path begins at the top: of a disk, on Windows with its letter,
/// or of somewhere else, as in `rust://`.
fn is_whole(path: &str) -> bool {
    path.starts_with('/') || path.contains("://") || path.as_bytes().get(1) == Some(&b':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_every_system_are_told_from_parts_of_one() {
        for whole in ["/home/me/lib.rs", "D:/work/lib.rs", "rust://core/lib.rs"] {
            assert!(is_whole(whole), "{whole}");
        }
        for part in ["src/lib.rs", "lib.rs", ""] {
            assert!(!is_whole(part), "{part}");
        }
    }

    #[test]
    fn a_module_without_names_or_lines_still_has_its_functions() {
        // (module (func) (func nop))
        let module = [
            0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
            0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // one type: no parameters, no results
            0x03, 0x03, 0x02, 0x00, 0x00, // two functions of it
            0x0a, 0x08, 0x02, // code: two bodies
            0x02, 0x00, 0x0b, // no locals, end
            0x03, 0x00, 0x01, 0x0b, // no locals, nop, end
        ];
        let symbols = Symbols::read(&module);
        let names: Vec<&str> = symbols
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect();
        assert_eq!(names, ["function 0", "function 1"]);
        // Each begins after its count of locals.
        assert_eq!(symbols.functions[0].entry, 24);
        assert_eq!(symbols.functions[1].entry, 27);
        assert_eq!(symbols.function_at(27).unwrap().name, "function 1");
        assert!(symbols.function_at(4).is_none());
        assert!(!symbols.has_lines());
        assert_eq!(symbols.line_at(27), None);
        assert_eq!(symbols.places_of_line("lib.rs", 3), (Vec::new(), 3));
    }

    #[test]
    fn bytes_that_are_not_a_module_say_nothing() {
        let symbols = Symbols::read(b"not a module at all");
        assert!(symbols.functions.is_empty());
        assert!(symbols.functions_named("main").is_empty());
    }
}
