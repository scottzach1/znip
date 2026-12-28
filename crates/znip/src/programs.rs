//! The programs that znip starts: itself, its editor, `ffmpeg` and `notify-send`. The only place
//! that may, so that nothing else can run what an app id or a path says.

use crate::session::Session;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use znip_core::geometry::Size;

/// Starts a daemon that outlives this command and its terminal.
pub fn daemon(session: &Session) -> Result<Child, String> {
    let error = |error: std::io::Error| format!("cannot start the background process: {error}");
    let mut options = OpenOptions::new();
    let options = options.append(true).create(true).mode(0o600);
    let log = options.open(session.log()).map_err(error)?;
    let program = std::env::current_exe().map_err(error)?;
    Command::new(program)
        .arg("daemon")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(error)
}

/// Opens the editor for a capture. The first thing that it reads tells it to close.
pub fn editor(capture: &Path, result: &Path, socket: &Path) -> Result<Child, String> {
    let error = |error: std::io::Error| format!("cannot start znip-edit: {error}");
    // Next to this program, so that both are from the same version.
    let program = std::env::current_exe().map_err(error)?;
    Command::new(program.with_file_name("znip-edit"))
        .args([capture, result, socket])
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        // Libraries could write without end into the log.
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(error)
}

/// Whether `ffmpeg` is installed.
pub fn has_encoder() -> bool {
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&folders).any(|folder| {
        let found = folder.join("ffmpeg").metadata();
        found.is_ok_and(|found| found.is_file() && found.mode() & 0o111 != 0)
    })
}

/// Starts to make an H.264 video from the frames written to it, as `matroska` has them. The
/// end of its input ends it, also when znip crashes. `file` is the same as `to`, and locked
/// until it has ended.
pub fn encoder(to: &Path, file: File) -> Result<Child, String> {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        // There is nothing to find out about the input, so it need not collect some first.
        .args(["-probesize", "32", "-analyzeduration", "0"])
        .args(["-f", "matroska", "-i", "pipe:0"])
        // The times stay as they are, in milliseconds.
        .args(["-fps_mode", "passthrough", "-enc_time_base:v", "1:1000"])
        // The colours of nearly all videos. Players guess others if nothing says so.
        .args([
            "-vf",
            "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        ])
        .args(["-colorspace", "bt709", "-color_range", "tv"])
        .args(["-color_primaries", "bt709", "-color_trc", "bt709"])
        // Fast enough for a large monitor. Text stays sharp.
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"])
        // Each after the one before, as the last would get a wrong length otherwise.
        .args(["-bf", "0"])
        // Of the sound, if there is any.
        .args(["-c:a", "aac", "-b:a", "160k"])
        // Every two seconds a place to jump to.
        .args(["-force_key_frames", "expr:gte(t,n_forced*2)"])
        // Lets a browser play it before it has everything.
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(to)
        .current_dir("/")
        .stdin(Stdio::piped())
        // It says nothing there, but so it has the lock.
        .stdout(file)
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("cannot start ffmpeg: {error}"))
}

/// Starts to listen to a source of PulseAudio, or of PipeWire in its place. Writes samples
/// of 16 bits for left and right, 48000 of them in a second, in pieces of that many bytes.
pub fn listener(source: &str, piece: usize) -> Result<Child, String> {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        // Without waiting for more than it needs.
        .args(["-fflags", "nobuffer", "-probesize", "32"])
        .args([
            "-analyzeduration",
            "0",
            "-fragment_size",
            &piece.to_string(),
        ])
        .args(["-f", "pulse", "-name", "znip", "-stream_name", "Recording"])
        .args(["-sample_rate", "48000", "-channels", "2", "-i", source])
        .args(["-f", "s16le", "-flush_packets", "1", "pipe:1"])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("cannot start ffmpeg: {error}"))
}

/// Starts to read the pictures of a camera, as in a mirror and in this size. Four bytes for
/// each pixel: blue, green, red and one that does not count.
pub fn camera(device: &Path, Size { width, height }: Size) -> Result<Child, String> {
    let filters = format!(
        "hflip,scale={width}:{height}:force_original_aspect_ratio=increase:flags=area,\
         crop={width}:{height}"
    );
    Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(["-fflags", "nobuffer", "-f", "v4l2"])
        // Nearly all have this one, and without compressing it. Others take one like it.
        .args(["-framerate", "30", "-video_size", "640x480", "-i"])
        .arg(device)
        .args(["-vf", &filters])
        .args(["-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("cannot start ffmpeg: {error}"))
}

/// A program that writes until nobody needs it any more. Dropping it ends it. It also ends
/// when znip does, as it cannot write any more.
pub struct Helper {
    child: Option<Child>,
    is_over: Arc<AtomicBool>,
}

impl Helper {
    /// `read` gets what it writes, on a thread, and returns whether it needs no more. `fail`
    /// hears why the program has ended by itself.
    pub fn new(
        mut child: Child,
        read: impl FnOnce(ChildStdout) -> bool + Send + 'static,
        fail: impl FnOnce(&str) + Send + 'static,
    ) -> Result<Self, String> {
        let from = child.stdout.take().ok_or("it has no output")?;
        let errors = child.stderr.take().ok_or("it has no output")?;
        let is_over = Arc::new(AtomicBool::new(false));
        let helper = Self {
            child: Some(child),
            is_over: is_over.clone(),
        };
        let run = move || {
            // At the same time, as the program would wait once nobody reads its errors.
            let (is_done, said) = std::thread::scope(|scope| {
                let said = scope.spawn(|| end_of(errors));
                (read(from), said.join().unwrap_or_default())
            });
            if is_done {
                return;
            }
            let last = last_line(&said).unwrap_or_else(|| "it has ended".into());
            if !is_over.load(Ordering::Acquire) {
                fail(&last.chars().take(300).collect::<String>());
            }
        };
        let thread = std::thread::Builder::new().name("helper".into());
        thread.spawn(run).map_err(|error| error.to_string())?;
        Ok(helper)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Release);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            reap(child);
        }
    }
}

/// Waits for a program somewhere else. In the daemon it would stay as a zombie otherwise.
fn reap(mut child: Child) {
    std::thread::spawn(move || {
        #[expect(clippy::disallowed_methods, reason = "it has its own thread")]
        child.wait()
    });
}

/// Waits for the editor. The error is the last thing it said.
pub fn wait_for_editor(editor: Child) -> Result<(), String> {
    // Done, or closed by the user.
    wait(editor, &[0, 3])
}

/// Waits for `ffmpeg` in the same way.
pub fn wait_for_encoder(encoder: Child) -> Result<(), String> {
    wait(encoder, &[0])
}

fn wait(mut program: Child, good: &[i32]) -> Result<(), String> {
    let said = program.stderr.take().map(end_of).unwrap_or_default();
    #[expect(clippy::disallowed_methods, reason = "it has its own thread")]
    let ended = program.wait().map_err(|error| error.to_string())?;
    if ended.code().is_some_and(|code| good.contains(&code)) {
        return Ok(());
    }
    let last = last_line(&said).unwrap_or_else(|| ended.to_string());
    Err(last.chars().take(300).collect())
}

/// Reads all that a program says, and returns the end of it. There is no limit to it all.
fn end_of(mut stderr: ChildStderr) -> Vec<u8> {
    let mut said = Vec::new();
    let mut part = [0; 4096];
    while let Ok(length @ 1..) = stderr.read(&mut part) {
        said.extend_from_slice(&part[..length]);
        said.drain(..said.len().saturating_sub(part.len()));
    }
    said
}

/// Shows a failure in a notification.
pub fn notify(error: &str) {
    // Notifications can have markup.
    let text = error.replace('&', "&amp;").replace('<', "&lt;");
    let started = Command::new("notify-send")
        .args(["--app-name=znip", "--", "znip", &text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(child) = started {
        reap(child);
    }
}

/// The last thing that a program said, if it said anything.
pub fn last_line(said: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(said);
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    last.map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_is_the_last_with_a_text() {
        let last = |said: &[u8]| last_line(said);
        assert_eq!(last(b"a\nb c\n\n  \n"), Some("b c".into()));
        assert_eq!(last(b"half \xff"), Some("half \u{fffd}".into()));
        assert_eq!(last(b" \n"), None);
    }
}
