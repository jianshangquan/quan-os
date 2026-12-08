//! Interactive shell: editor + command table.

mod commands;
mod editor;
mod wizard;

use pc_keyboard::{DecodedKey, KeyCode};

use crate::console::{self, Color};
use crate::input;
use crate::net;
use crate::usb;
use crate::{print, println};

use editor::Editor;

pub fn run() -> ! {
    if let Some(drive) = crate::boot::cmdline_install_drive() {
        println!("(cmdline) install {drive}");
        wizard::run(Some(drive));
    } else {
        // Live ISO: offer the text setup wizard when a disk is (or isn't) present.
        wizard::maybe_offer_on_boot();
    }
    if let Some(cmd) = crate::boot::cmdline_exec() {
        println!("(cmdline) exec {cmd}");
        match crate::proc::exec(cmd, &[]) {
            Ok(code) => println!("exit status {code}"),
            Err(e) => println!("exec: {e}"),
        }
    }

    let mut ed = Editor::new();
    prompt();
    ed.reset_after_prompt();

    loop {
        net::poll();
        usb::poll();

        // Always sleep on PIT so soft-repeat advances on a steady clock.
        x86_64::instructions::interrupts::enable_and_hlt();
        ed.tick_blink();

        // Drain real key events first so soft-repeat cannot starve typing.
        while let Some(key) = input::read_key_hw() {
            dispatch_key(key, &mut ed);
        }
        // At most one synthesized repeat per timer tick while held.
        if let Some(key) = input::read_key_repeat() {
            dispatch_key(key, &mut ed);
        }
    }
}

fn dispatch_key(key: DecodedKey, ed: &mut Editor) {
    match key {
        DecodedKey::Unicode(c) => handle_char(c, ed),
        DecodedKey::RawKey(code) => handle_raw(code, ed),
    }
}

fn prompt() {
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(Color::GREEN);
    }
    print!("quan> ");
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(Color::WHITE);
    }
}

fn handle_raw(code: KeyCode, ed: &mut Editor) {
    let shift = input::shift_held();
    match code {
        KeyCode::ArrowLeft => {
            if ed.cursor > 0 || shift {
                let new = ed.cursor.saturating_sub(1);
                ed.move_cursor(new, shift);
            }
        }
        KeyCode::ArrowRight => {
            if ed.cursor < ed.line.len() || shift {
                let new = (ed.cursor + 1).min(ed.line.len());
                ed.move_cursor(new, shift);
            }
        }
        KeyCode::Home => ed.move_cursor(0, shift),
        KeyCode::End => ed.move_cursor(ed.line.len(), shift),
        KeyCode::Delete => ed.delete_forward(),
        KeyCode::Backspace => ed.backspace(),
        KeyCode::Escape => {
            ed.clear_selection();
            ed.redraw();
        }
        KeyCode::LShift
        | KeyCode::RShift
        | KeyCode::LControl
        | KeyCode::RControl
        | KeyCode::RControl2
        | KeyCode::LAlt
        | KeyCode::RAlt2 => {}
        _ => {}
    }
}

fn handle_char(c: char, ed: &mut Editor) {
    match c {
        '\n' => {
            ed.hide_cursor();
            ed.clear_selection();
            println!();
            commands::execute(&ed.line);
            ed.line.clear();
            ed.cursor = 0;
            // Missed key-ups (common in UTM) can leave backspace/ctrl "held"
            // and make the next prompt look dead — reset input state.
            input::clear_input();
            prompt();
            ed.reset_after_prompt();
        }
        '\u{8}' => ed.backspace(),
        '\u{1}' => ed.select_all(),
        '\u{3}' => ed.copy(),
        '\u{16}' => ed.paste(),
        '\u{18}' => ed.cut(),
        c if !c.is_control() => ed.insert(c),
        _ => {}
    }
}
