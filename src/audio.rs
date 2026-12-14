//! Sound decay.
//!
//! ffplay already knows how to decode and output everything, so we don't link
//! an audio stack. Each "remembering" restart gets a filter chain built from
//! the current rot value: lowpass, bit reduction, wobble, echo.

use std::path::Path;
use std::process::{Child, Command, Stdio};

pub struct Audio {
    child: Option<Child>,
}

impl Audio {
    pub fn new() -> Self {
        Self { child: None }
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn play(&mut self, path: &Path, time: f64, rot: f32) {
        self.stop();

        let filter = filter_chain(rot);
        let mut command = Command::new("ffplay");
        command.args(["-nodisp", "-autoexit", "-loglevel", "error", "-nostats"]);

        if time > 0.05 {
            command.arg("-ss").arg(format!("{time:.3}"));
        }

        command
            .arg("-i")
            .arg(path)
            .arg("-vn")
            .arg("-af")
            .arg(filter)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Ok(child) = command.spawn() {
            self.child = Some(child);
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn filter_chain(rot: f32) -> String {
    let rot = rot.clamp(0.0, 1.0);
    if rot <= 0.01 {
        return "anull".to_owned();
    }

    let cutoff = 16_000.0 - 14_500.0 * rot;
    let bits = 16.0 - 12.0 * rot;
    let mix = 0.2 + 0.8 * rot;
    let samples = 1.0 + 20.0 * rot;

    let mut filter = format!(
        "lowpass=f={cutoff:.0}:poles=2,acrusher=bits={bits:.1}:mix={mix:.2}:mode=log:samples={samples:.1}"
    );

    if rot > 0.25 {
        filter.push_str(&format!(
            ",vibrato=f={:.2}:d={:.2}",
            1.0 + 4.0 * rot,
            0.05 + 0.35 * rot
        ));
    }
    if rot > 0.5 {
        filter.push_str(&format!(
            ",aecho=0.8:0.7:{:.0}|{:.0}:0.25|0.2",
            40.0 + 80.0 * rot,
            90.0 + 160.0 * rot
        ));
    }

    filter.push_str(",volume=0.7");
    filter
}
