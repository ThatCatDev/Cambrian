//! Lets LLDB look into an app that is held: the `lldb` command of the
//! debugging port.
//!
//! LLDB knows how to debug WebAssembly through a program that speaks
//! GDB's remote protocol with a few packets added (`process connect
//! --plugin wasm`). This is that program, for one app: it says where the
//! app is, hands over the app's code (which carries the debug information
//! its author built it with) and its memory, and sets breakpoints and
//! steps as LLDB asks. LLDB does the rest, which is the hard part: it
//! reads the debug information and shows variables by their names, with
//! their types, as the language has them.
//!
//! An address is as LLDB's WebAssembly support has it: the top two bits
//! say what it is in (0 memory, 1 a module's code), the next thirty which
//! module, the low thirty-two where.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use platform_host::{Answer, DebugCommand, Question, StepKind};
use platform_render::remote::Happened;

/// The most bytes read for LLDB at once, and the longest packet taken.
const MAX_READ: u32 = 0x8000;
const MAX_PACKET: usize = 1 << 16;
/// The most breakpoints LLDB may have set at once.
const MAX_BREAKS: usize = 256;
/// How long LLDB has to connect once the port is opened for it.
pub const TIME_TO_CONNECT: Duration = Duration::from_secs(120);

/// The app, as far as this needs it.
pub trait Target {
    fn ask(&mut self, question: Question) -> Answer;
    fn tell(&mut self, command: DebugCommand);
    /// What has happened to the app since this was last asked, waiting
    /// up to `wait` for something to.
    fn happened(&mut self, wait: Duration) -> Option<Happened>;
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn code_address(module: u32, pc: u32) -> u64 {
    1 << 62 | u64::from(module & 0x3fff_ffff) << 32 | u64::from(pc)
}

/// What an address is in, which module, and where.
fn split(address: u64) -> (u8, u32, u32) {
    (
        (address >> 62) as u8,
        (address >> 32) as u32 & 0x3fff_ffff,
        address as u32,
    )
}

/// Two numbers written in hex with something between: `4000,100`.
fn pair(text: &str, between: char) -> Option<(u64, u64)> {
    let (one, other) = text.split_once(between)?;
    let other = other.split([',', ';', ':']).next()?;
    Some((
        u64::from_str_radix(one, 16).ok()?,
        u64::from_str_radix(other, 16).ok()?,
    ))
}

/// What comes of a packet.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Say(String),
    /// The app goes on: the answer is where it is next held.
    Go,
    /// Said, and then the conversation is over.
    End(String),
}

/// One conversation with LLDB about one app.
pub struct Stub<T: Target> {
    target: T,
    /// Whether the app is held, and if so whether at a fault.
    held: Option<bool>,
    /// Where it is, innermost call first, once asked while held.
    stack: Option<Vec<(u32, u32)>>,
    modules: Option<Vec<u32>>,
    breaks: Vec<(u32, u32)>,
    /// Whether LLDB asked for the app to be held, and it has not been.
    interrupting: bool,
    /// Whether the app was last let go for one step.
    stepping: bool,
}

impl<T: Target> Stub<T> {
    pub fn new(target: T, held: Option<bool>) -> Self {
        Self {
            target,
            held,
            stack: None,
            modules: None,
            breaks: Vec::new(),
            interrupting: false,
            stepping: false,
        }
    }

    fn stack(&mut self) -> &[(u32, u32)] {
        if self.stack.is_none() {
            let stack = match self.target.ask(Question::Stack) {
                Answer::Stack(stack) => stack,
                _ => Vec::new(),
            };
            self.stack = Some(stack);
        }
        self.stack.as_deref().unwrap_or_default()
    }

    fn modules(&mut self) -> &[u32] {
        if self.modules.is_none()
            && let Answer::Modules(sizes) = self.target.ask(Question::Modules)
        {
            self.modules = Some(sizes);
        }
        self.modules.as_deref().unwrap_or_default()
    }

    fn pc(&mut self) -> u64 {
        match self.stack().first() {
            Some((module, pc)) => code_address(*module, *pc),
            None => 0,
        }
    }

    /// Why the app is where it is: a signal, and for a step that is done
    /// or a breakpoint of LLDB's own, that it is that. LLDB goes by both.
    fn stop_reply(&mut self) -> String {
        let here = self.stack().first().copied();
        let at_break = here.is_some_and(|here| self.breaks.contains(&here));
        let stepped = std::mem::take(&mut self.stepping);
        let (signal, reason) = match (self.held, std::mem::take(&mut self.interrupting)) {
            // A fault reads as a bad access, and an app held because LLDB
            // asked as an interrupt.
            (Some(true), _) => (11, ""),
            _ if at_break => (5, "reason:breakpoint;"),
            _ if stepped => (5, "reason:trace;"),
            (_, true) => (2, ""),
            // Held by the browser: its own breakpoint, or its pause.
            _ => (5, ""),
        };
        // Where it is goes with the news, so that LLDB does not go by
        // where it last knew the app to be.
        let pc = hex(&self.pc().to_le_bytes());
        format!("T{signal:02x}thread:1;threads:1;00:{pc};{reason}")
    }

    fn bytes(&mut self, question: Question) -> String {
        match self.target.ask(question) {
            Answer::Bytes(bytes) if !bytes.is_empty() => hex(&bytes),
            _ => "E01".to_owned(),
        }
    }

    /// A value of a call: `qWasmLocal:FRAME;INDEX`.
    fn value(&mut self, rest: &str, ask: fn(u32, u32) -> Question) -> String {
        let numbers = rest.split_once(';').and_then(|(frame, index)| {
            let index = index.trim_end_matches(';');
            Some((frame.parse().ok()?, index.parse().ok()?))
        });
        match numbers {
            Some((frame, index)) => self.bytes(ask(frame, index)),
            None => "E01".to_owned(),
        }
    }

    fn libraries(&mut self) -> String {
        let mut list = String::from("<library-list>");
        for (index, size) in self.modules().to_vec().into_iter().enumerate() {
            if size > 0 {
                let address = code_address(index as u32, 0);
                list.push_str(&format!(
                    "<library name=\"app-module-{index}\"><section address=\"{address}\"/></library>"
                ));
            }
        }
        list + "</library-list>"
    }

    /// Lets the app go, as LLDB asked, after forgetting where it was.
    fn go(&mut self, command: DebugCommand) -> Reply {
        if self.held.is_none() {
            return Reply::Go;
        }
        // What happened before now is not news.
        while let Some(happened) = self.target.happened(Duration::ZERO) {
            if happened == Happened::Stopped {
                return Reply::End("W00".to_owned());
            }
        }
        self.stack = None;
        self.held = None;
        self.target.tell(command);
        Reply::Go
    }

    /// Answers one packet.
    pub fn packet(&mut self, packet: &str) -> Reply {
        let say = |text: &str| Reply::Say(text.to_owned());
        let triple = hex(b"wasm32-unknown-unknown-wasm");
        if let Some(rest) = packet.strip_prefix("qXfer:libraries:read::") {
            let list = self.libraries();
            let Some((offset, length)) = pair(rest, ',') else {
                return say("E01");
            };
            let start = (offset as usize).min(list.len());
            let end = start.saturating_add(length as usize).min(list.len());
            let more = if end < list.len() { 'm' } else { 'l' };
            return Reply::Say(format!("{more}{}", &list[start..end]));
        }
        if let Some(rest) = packet.strip_prefix("qWasmCallStack:") {
            let _ = rest;
            let addresses: Vec<u8> = self
                .stack()
                .to_vec()
                .into_iter()
                .flat_map(|(module, pc)| code_address(module, pc).to_le_bytes())
                .collect();
            return Reply::Say(hex(&addresses));
        }
        if let Some(rest) = packet.strip_prefix("qWasmLocal:") {
            return Reply::Say(self.value(rest, |frame, index| Question::Local { frame, index }));
        }
        if let Some(rest) = packet.strip_prefix("qWasmStackValue:") {
            let ask = |frame, index| Question::Operand { frame, index };
            return Reply::Say(self.value(rest, ask));
        }
        if let Some(rest) = packet.strip_prefix("qWasmGlobal:") {
            return Reply::Say(self.value(rest, |frame, index| Question::Global { frame, index }));
        }
        if let Some(rest) = packet.strip_prefix("qMemoryRegionInfo:") {
            let Ok(address) = u64::from_str_radix(rest, 16) else {
                return say("E01");
            };
            let (kind, module, offset) = split(address);
            let size = self.modules().get(module as usize).copied().unwrap_or(0);
            return Reply::Say(match kind {
                0 => format!(
                    "start:{:x};size:100000000;permissions:rw;",
                    address & !0xffff_ffff
                ),
                1 if offset < size => {
                    format!(
                        "start:{:x};size:{size:x};permissions:rx;",
                        code_address(module, 0)
                    )
                }
                _ => "E01".to_owned(),
            });
        }
        if let Some(rest) = packet.strip_prefix('m') {
            let Some((address, length)) = pair(rest, ',') else {
                return say("E01");
            };
            let (kind, module, offset) = split(address);
            let length = (length as u32).min(MAX_READ);
            return Reply::Say(match kind {
                0 => self.bytes(Question::Memory {
                    address: offset,
                    length,
                }),
                1 => self.bytes(Question::Code {
                    module,
                    offset,
                    length,
                }),
                _ => "E01".to_owned(),
            });
        }
        if let Some(rest) = packet
            .strip_prefix("Z0,")
            .map(|rest| (rest, true))
            .or(packet.strip_prefix("z0,").map(|rest| (rest, false)))
        {
            let (rest, on) = rest;
            let Some((address, _)) = pair(rest, ',') else {
                return say("E01");
            };
            let (kind, module, pc) = split(address);
            if kind != 1 || (on && self.breaks.len() >= MAX_BREAKS) {
                return say("E01");
            }
            self.breaks.retain(|at| *at != (module, pc));
            if on {
                self.breaks.push((module, pc));
            }
            self.target.tell(DebugCommand::BreakAt { module, pc, on });
            return say("OK");
        }
        let verb = packet.split([':', ';', ',']).next().unwrap_or(packet);
        match verb {
            "?" | "qThreadStopInfo1" => match self.held {
                Some(_) => Reply::Say(self.stop_reply()),
                None => say("OK"),
            },
            "qSupported" => say("PacketSize=20000;QStartNoAckMode+;qXfer:libraries:read+"),
            "QStartNoAckMode" | "QThreadSuffixSupported" | "QListThreadsInStopReply" => say("OK"),
            "qHostInfo" => Reply::Say(format!("triple:{triple};endian:little;ptrsize:4;")),
            "qProcessInfo" => Reply::Say(format!(
                "pid:1;parent-pid:1;triple:{triple};endian:little;ptrsize:4;"
            )),
            "qC" => say("QC1"),
            "qfThreadInfo" => say("m1"),
            "qsThreadInfo" => say("l"),
            "qAttached" => say("1"),
            "qRegisterInfo0" => say(
                "name:pc;alt-name:pc;bitsize:64;offset:0;encoding:uint;format:hex;set:General Purpose Registers;gcc:16;dwarf:16;generic:pc;",
            ),
            "vCont?" => say("vCont;c;C;s;S"),
            "D" => Reply::End("OK".to_owned()),
            "k" | "vKill" => Reply::End(String::new()),
            _ if verb.starts_with("qRegisterInfo") => say("E45"),
            _ if verb.starts_with('H') => say("OK"),
            // The one register there is: where the app is.
            _ if verb.starts_with('p') || verb == "g" => {
                let pc = self.pc();
                Reply::Say(hex(&pc.to_le_bytes()))
            }
            _ if packet.starts_with("vCont;s") || verb == "s" || verb.starts_with('S') => {
                // Where it went wrong there is no stepping on from.
                match self.held {
                    Some(true) => Reply::Say(self.stop_reply()),
                    _ => {
                        self.stepping = true;
                        self.go(DebugCommand::Step(StepKind::Instruction))
                    }
                }
            }
            _ if packet.starts_with("vCont;c")
                || packet.starts_with("vCont;C")
                || verb == "c"
                || verb.starts_with('C') =>
            {
                self.stepping = false;
                self.go(DebugCommand::Continue)
            }
            // Not something this does; LLDB goes without.
            _ => say(""),
        }
    }

    /// LLDB asks for the app to be held where it is.
    pub fn interrupt(&mut self) {
        if self.held.is_none() {
            self.interrupting = true;
            self.target.tell(DebugCommand::Pause);
        }
    }

    /// What to tell LLDB of what has happened to the app while it ran,
    /// if anything: where it is held, or that it has ended.
    pub fn running(&mut self, wait: Duration) -> Option<Reply> {
        match self.target.happened(wait)? {
            Happened::Held { fault } => {
                self.held = Some(fault);
                Some(Reply::Say(self.stop_reply()))
            }
            Happened::Stopped => Some(Reply::End("W00".to_owned())),
            Happened::LetGo => None,
        }
    }

    /// LLDB has gone: its breakpoints go with it, and an app it was
    /// holding goes on, unless it is held where it went wrong, which is
    /// left for the Debugger pane to show.
    pub fn end(&mut self) {
        for (module, pc) in std::mem::take(&mut self.breaks) {
            let off = DebugCommand::BreakAt {
                module,
                pc,
                on: false,
            };
            self.target.tell(off);
        }
        // What it is now, not what it was when last looked at.
        while let Some(happened) = self.target.happened(Duration::ZERO) {
            self.held = match happened {
                Happened::Held { fault } => Some(fault),
                Happened::LetGo => None,
                Happened::Stopped => return,
            };
        }
        if self.held == Some(false) {
            self.target.tell(DebugCommand::Continue);
        }
    }
}

/// A packet as it goes on the wire: `$text#checksum`.
fn framed(text: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(text.len() + 4);
    for byte in text.bytes() {
        match byte {
            b'#' | b'$' | b'}' | b'*' => body.extend([b'}', byte ^ 0x20]),
            _ => body.push(byte),
        }
    }
    let sum = body.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    let mut packet = vec![b'$'];
    packet.extend(body);
    packet.extend(format!("#{sum:02x}").bytes());
    packet
}

/// What LLDB sent, taken off the front of `buffer` a piece at a time.
#[derive(Debug, PartialEq)]
enum Sent {
    Packet(String),
    Interrupt,
    /// A packet that arrived damaged, to be asked for again.
    Damaged,
}

fn take(buffer: &mut Vec<u8>) -> Option<Sent> {
    loop {
        match buffer.first()? {
            b'+' | b'-' => {
                buffer.remove(0);
            }
            3 => {
                buffer.remove(0);
                return Some(Sent::Interrupt);
            }
            b'$' => break,
            _ => {
                buffer.remove(0);
            }
        }
    }
    let end = buffer.iter().position(|byte| *byte == b'#')?;
    if buffer.len() < end + 3 {
        return None;
    }
    let packet: Vec<u8> = buffer.drain(..end + 3).collect();
    let (body, sum) = (&packet[1..end], &packet[end + 1..]);
    let said = std::str::from_utf8(sum)
        .ok()
        .and_then(|sum| u8::from_str_radix(sum, 16).ok());
    let counted = body.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    if said != Some(counted) {
        return Some(Sent::Damaged);
    }
    let mut text = Vec::with_capacity(body.len());
    let mut bytes = body.iter();
    while let Some(byte) = bytes.next() {
        match byte {
            b'}' => text.extend(bytes.next().map(|escaped| escaped ^ 0x20)),
            _ => text.push(*byte),
        }
    }
    Some(Sent::Packet(String::from_utf8_lossy(&text).into_owned()))
}

/// Talks with LLDB over `stream` until either side is done.
pub fn serve<T: Target>(mut stream: TcpStream, stub: &mut Stub<T>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_nodelay(true);
    let (mut buffer, mut chunk) = (Vec::new(), [0u8; 4096]);
    // Whether each packet is still acknowledged, and whether the app is
    // going on with LLDB waiting to hear where it is next held.
    let (mut acks, mut going) = (true, false);
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => buffer.extend(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
        if buffer.len() > MAX_PACKET {
            return;
        }
        while let Some(sent) = take(&mut buffer) {
            let packet = match sent {
                Sent::Interrupt => {
                    stub.interrupt();
                    continue;
                }
                Sent::Damaged => {
                    let _ = stream.write_all(b"-");
                    continue;
                }
                Sent::Packet(packet) => packet,
            };
            if acks && stream.write_all(b"+").is_err() {
                return;
            }
            if packet == "QStartNoAckMode" {
                acks = false;
            }
            let (text, over) = match stub.packet(&packet) {
                Reply::Go => {
                    going = true;
                    continue;
                }
                Reply::Say(text) => (text, false),
                Reply::End(text) => (text, true),
            };
            if stream.write_all(&framed(&text)).is_err() || over {
                return;
            }
        }
        if going {
            let (text, over) = match stub.running(Duration::from_millis(20)) {
                None => continue,
                Some(Reply::End(text)) => (text, true),
                Some(Reply::Say(text)) => (text, false),
                Some(Reply::Go) => continue,
            };
            going = false;
            if stream.write_all(&framed(&text)).is_err() || over {
                return;
            }
        }
    }
}

/// Opens a port on this computer for LLDB to connect to, once, and gives
/// its number. `target` is made, and the conversation had, on a thread of
/// its own; `done` is called when it is over or nobody came.
pub fn open<T: Target + Send + 'static>(
    target: T,
    held: Option<bool>,
    done: impl FnOnce() + Send + 'static,
) -> std::io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("lldb-port".into())
        .spawn(move || {
            let opened = Instant::now();
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break Some(stream),
                    Err(_) if opened.elapsed() < TIME_TO_CONNECT => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break None,
                }
            };
            // One debugger, once: nobody else is let in.
            drop(listener);
            if let Some(stream) = stream
                && stream.set_nonblocking(false).is_ok()
            {
                let mut stub = Stub::new(target, held);
                serve(stream, &mut stub);
                stub.end();
            }
            done();
        })?;
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// An app held in `share`, called from `pressed`, in its second module.
    #[derive(Default)]
    struct Fake {
        told: Vec<DebugCommand>,
        happens: VecDeque<Happened>,
    }

    impl Target for &mut Fake {
        fn ask(&mut self, question: Question) -> Answer {
            match question {
                Question::Modules => Answer::Modules(vec![0, 0x9000]),
                Question::Stack => Answer::Stack(vec![(1, 0x1234), (1, 0x2001)]),
                Question::Local { frame: 0, index: 2 } => Answer::Bytes(vec![7, 0, 0, 0]),
                Question::Global { frame: 0, index: 0 } => Answer::Bytes(vec![0, 0, 0x10, 0]),
                Question::Memory { address, length } => {
                    Answer::Bytes((address..address + length).map(|at| at as u8).collect())
                }
                Question::Code {
                    module: 1,
                    offset: 0,
                    length,
                } => Answer::Bytes(b"\0asm\x01\0\0\0"[..length as usize].to_vec()),
                _ => Answer::No,
            }
        }
        fn tell(&mut self, command: DebugCommand) {
            self.told.push(command);
        }
        fn happened(&mut self, _: Duration) -> Option<Happened> {
            self.happens.pop_front()
        }
    }

    fn say(text: &str) -> Reply {
        Reply::Say(text.to_owned())
    }

    #[test]
    fn lldb_is_told_where_the_app_is_and_what_it_holds() {
        let mut fake = Fake::default();
        let mut stub = Stub::new(&mut fake, Some(false));
        assert_eq!(
            stub.packet("?"),
            say("T05thread:1;threads:1;00:3412000001000040;")
        );
        assert!(
            matches!(stub.packet("qSupported:xmlRegisters=i386"), Reply::Say(said) if said.contains("qXfer:libraries:read+"))
        );
        // The triple is `wasm32-unknown-unknown-wasm`, in hex.
        assert!(
            matches!(stub.packet("qHostInfo"), Reply::Say(said) if said.starts_with("triple:7761736d33322d") && said.ends_with("ptrsize:4;"))
        );
        // Only modules with code are listed, each at its own address.
        assert_eq!(
            stub.packet("qXfer:libraries:read::0,1000"),
            say(
                "l<library-list><library name=\"app-module-1\"><section address=\"4611686022722355200\"/></library></library-list>"
            )
        );
        assert_eq!(stub.packet("qXfer:libraries:read::0,5"), say("m<libr"));
        // Calls innermost first, each address with its low byte first.
        assert_eq!(
            stub.packet("qWasmCallStack:1"),
            say("34120000010000400120000001000040")
        );
        assert_eq!(stub.packet("p0;thread:1;"), say("3412000001000040"));
        assert_eq!(stub.packet("qWasmLocal:0;2"), say("07000000"));
        assert_eq!(stub.packet("qWasmGlobal:0;0"), say("00001000"));
        assert_eq!(stub.packet("qWasmLocal:9;0"), say("E01"));
        assert_eq!(stub.packet("qWasmStackValue:x"), say("E01"));
        // Memory, and a module's code, by what the address is in.
        assert_eq!(stub.packet("m10,4"), say("10111213"));
        assert_eq!(stub.packet("m4000000100000000,4"), say("0061736d"));
        assert_eq!(stub.packet("m4000000700000000,4"), say("E01"));
        assert_eq!(stub.packet("mnonsense"), say("E01"));
        assert_eq!(
            stub.packet("qMemoryRegionInfo:4000000100000010"),
            say("start:4000000100000000;size:9000;permissions:rx;")
        );
        // What it does not do is answered with nothing, which LLDB takes.
        assert_eq!(stub.packet("qSymbol::"), say(""));
        assert_eq!(stub.packet("Z2,10,4"), say(""));
    }

    #[test]
    fn lldb_breaks_steps_and_lets_go() {
        let mut fake = Fake::default();
        {
            let mut stub = Stub::new(&mut fake, Some(false));
            assert_eq!(stub.packet("Z0,4000000100001240,1"), say("OK"));
            // A breakpoint in memory is no breakpoint.
            assert_eq!(stub.packet("Z0,1240,1"), say("E01"));
            assert_eq!(stub.packet("vCont;s:1"), Reply::Go);
            assert_eq!(stub.running(Duration::ZERO), None);
        }
        fake.happens
            .extend([Happened::LetGo, Happened::Held { fault: false }]);
        {
            let mut stub = Stub::new(&mut fake, None);
            stub.stepping = true;
            assert_eq!(stub.running(Duration::ZERO), None);
            assert_eq!(
                stub.running(Duration::ZERO),
                Some(say(
                    "T05thread:1;threads:1;00:3412000001000040;reason:trace;"
                ))
            );
            // Held again where LLDB itself asked for a break.
            stub.breaks.push((1, 0x1234));
            assert_eq!(
                stub.packet("?"),
                say("T05thread:1;threads:1;00:3412000001000040;reason:breakpoint;")
            );
            stub.breaks.clear();
            assert_eq!(stub.packet("c"), Reply::Go);
            // Held because LLDB asked reads as an interrupt.
            stub.interrupt();
        }
        fake.happens.push_back(Happened::Held { fault: false });
        {
            let mut stub = Stub::new(&mut fake, None);
            stub.interrupting = true;
            assert_eq!(
                stub.running(Duration::ZERO),
                Some(say("T02thread:1;threads:1;00:3412000001000040;"))
            );
            stub.breaks.push((1, 0x1240));
            // LLDB goes: its breakpoint goes, and the app goes on.
            assert_eq!(stub.packet("D"), Reply::End("OK".to_owned()));
            stub.end();
        }
        let at = |on| DebugCommand::BreakAt {
            module: 1,
            pc: 0x1240,
            on,
        };
        assert_eq!(
            fake.told,
            [
                at(true),
                DebugCommand::Step(StepKind::Instruction),
                DebugCommand::Continue,
                DebugCommand::Pause,
                at(false),
                DebugCommand::Continue,
            ]
        );
    }

    #[test]
    fn an_app_held_where_it_went_wrong_is_looked_at_and_not_stepped() {
        let mut fake = Fake::default();
        let mut stub = Stub::new(&mut fake, Some(true));
        assert_eq!(
            stub.packet("?"),
            say("T0bthread:1;threads:1;00:3412000001000040;")
        );
        assert_eq!(
            stub.packet("s"),
            say("T0bthread:1;threads:1;00:3412000001000040;")
        );
        // Going on from there is its end.
        assert_eq!(stub.packet("c"), Reply::Go);
        drop(stub);
        fake.happens.push_back(Happened::Stopped);
        let mut stub = Stub::new(&mut fake, None);
        assert_eq!(
            stub.running(Duration::ZERO),
            Some(Reply::End("W00".to_owned()))
        );
        stub.end();
        assert_eq!(fake.told, [DebugCommand::Continue]);
    }

    #[test]
    fn packets_are_framed_and_checked() {
        assert_eq!(framed("OK"), b"$OK#9a");
        assert_eq!(framed(""), b"$#00");
        assert_eq!(framed("a#b"), b"$a}\x03b#43");
        let mut buffer = b"+$qC#b4\x03$m10,4#00$a}\x03b#43$half".to_vec();
        assert_eq!(take(&mut buffer), Some(Sent::Packet("qC".into())));
        assert_eq!(take(&mut buffer), Some(Sent::Interrupt));
        assert_eq!(take(&mut buffer), Some(Sent::Damaged));
        assert_eq!(take(&mut buffer), Some(Sent::Packet("a#b".into())));
        // The rest has not all arrived yet.
        assert_eq!(take(&mut buffer), None);
        assert_eq!(buffer, b"$half");
        assert_eq!(split(code_address(3, 0x42)), (1, 3, 0x42));
        assert_eq!(split(0x1000), (0, 0, 0x1000));
    }
}
