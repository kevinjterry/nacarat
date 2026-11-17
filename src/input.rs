//! Input polling on its own thread, so quick taps and button presses aren't missed
//! when the viewfinder is slow (the main loop only runs once per frame, ~10 fps on
//! heavy profiles). Events are queued and handled in order by the main loop.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::shutter::{Button, Shutter};
use crate::touch::{Point, Touch};

/// How often touch and buttons are checked.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Consecutive empty touch reads before a finger counts as lifted. Smooths over the
/// controller briefly dropping a held touch (seen mid-drag).
const RELEASE_READS: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Finger down, and when.
    Press(Point, Instant),
    /// Finger moved while down.
    Move(Point),
    /// Finger lifted, and when (the first empty read).
    Release(Instant),
    /// A physical shutter button was pressed.
    Shutter(Button),
}

/// Starts the polling thread; events arrive on the returned receiver.
pub fn spawn(touch: Touch<'static>, shutter: Shutter<'static>) -> std::io::Result<Receiver<Input>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("input".into())
        .stack_size(4096)
        .spawn(move || run(touch, shutter, tx))?;
    Ok(rx)
}

fn run(mut touch: Touch<'static>, mut shutter: Shutter<'static>, tx: Sender<Input>) {
    let mut last: Option<Point> = None;
    let mut empty_reads = 0u8;
    let mut lifted_at = Instant::now();
    loop {
        let mut events = Vec::new();
        match touch.read() {
            Ok(Some(pt)) => {
                empty_reads = 0;
                match last {
                    None => events.push(Input::Press(pt, Instant::now())),
                    Some(prev) if prev != pt => events.push(Input::Move(pt)),
                    Some(_) => {}
                }
                last = Some(pt);
            }
            Ok(None) => {
                if last.is_some() {
                    if empty_reads == 0 {
                        lifted_at = Instant::now();
                    }
                    empty_reads += 1;
                    if empty_reads >= RELEASE_READS {
                        events.push(Input::Release(lifted_at));
                        last = None;
                    }
                }
            }
            Err(e) => log::warn!("touch read failed: {e}"),
        }
        if let Some(button) = shutter.poll() {
            events.push(Input::Shutter(button));
        }
        for event in events {
            if tx.send(event).is_err() {
                return; // main loop gone
            }
        }
        thread::sleep(POLL_INTERVAL);
    }
}
