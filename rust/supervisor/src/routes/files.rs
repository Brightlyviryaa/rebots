//! Reading and writing files in a computer.

use http::{Response, StatusCode};
use rakazo_core::body::Body;
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, parse_number, safe_integer, trim};
use serde_json::{Value, json};

use super::{Call, Handled, failed, ok, refuse};
use crate::actions::{in_home, relative};
use crate::check::{Checked, Invalid, Object, require};
use crate::computer::create::printed;
use crate::exec::Command;

const TOO_LARGE: i64 = 42;
const READ: &str = "import base64, sys
target, limit = sys.argv[1], int(sys.argv[2])
with open(target, 'rb') as source:
  content = source.read() if limit < 0 else source.read(limit + 1)
if limit >= 0 and len(content) > limit: sys.exit(42)
sys.stdout.write(base64.b64encode(content).decode())";
const LIST: &str = "import json, os, stat, sys
root, rel = sys.argv[1], sys.argv[2]
out = []
for item in os.scandir(root):
  if item.is_symlink(): continue
  info = item.stat(follow_symlinks=False)
  child = '/'.join(x for x in (rel, item.name) if x)
  out.append({'path': child, 'kind': 'dir' if item.is_dir(follow_symlinks=False) else 'file', 'size': info.st_size, **({'executable': True} if item.is_file(follow_symlinks=False) and bool(info.st_mode & stat.S_IXUSR) else {})})
print(json.dumps(sorted(out, key=lambda x: x['path'])))";

/// `Buffer.from(text, "base64")`: takes both alphabets, skips anything else and ends at the first
/// `=`. Decodes in place, because a file can be large.
fn decode(text: String) -> Vec<u8> {
    let mut bytes = text.into_bytes();
    let (mut kept, mut bits, mut have) = (0, 0u32, 0);
    for at in 0..bytes.len() {
        let value = match bytes.get(at) {
            Some(byte @ b'A'..=b'Z') => byte - b'A',
            Some(byte @ b'a'..=b'z') => byte - b'a' + 26,
            Some(byte @ b'0'..=b'9') => byte - b'0' + 52,
            Some(b'+' | b'-') => 62,
            Some(b'/' | b'_') => 63,
            Some(b'=') | None => break,
            Some(_) => continue,
        };
        bits = (bits << 6) | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            let [.., byte] = (bits >> have).to_be_bytes();
            if let Some(place) = bytes.get_mut(kept) {
                *place = byte;
            }
            kept += 1;
        }
    }
    bytes.truncate(kept);
    bytes
}

struct File {
    path: String,
    content: String,
    executable: bool,
}

impl File {
    fn parse(mut body: Value, most: usize) -> Checked<Self> {
        let checked = Object::of(&body)?;
        let path = checked.text("path")?.to_owned();
        let executable = checked.maybe_flag("executable")?.unwrap_or(false);
        require(length(checked.text("content")?) <= most)?;
        let content = match body.get_mut("content").map(Value::take) {
            Some(Value::String(content)) => content,
            _ => return Err(Invalid),
        };
        Ok(Self {
            path,
            content,
            executable,
        })
    }
}

impl Call {
    async fn try_read(&self) -> Result<Response<Body>, Failure> {
        self.app.computer(&self.id, &self.who()).await?;
        let inside = relative(&self.query("path").unwrap_or_default())?;
        let target = in_home(&inside);
        if self.query("mode").as_deref() != Some("read") {
            let list = Command::new(["python3", "-c", LIST, &target, &inside]);
            let output = self.run(list).await?;
            if output.code != 0 {
                let error = output.failure("directory not found");
                return Ok(refuse(StatusCode::NOT_FOUND, &error.message));
            }
            return Ok(ok(&printed(&output.stdout)?));
        }
        let limit = match self.query("maxBytes") {
            None => None,
            Some(limit) => {
                let limit = parse_number(&limit).and_then(safe_integer);
                let Some(limit) = limit.filter(|limit| *limit >= 0) else {
                    return Ok(refuse(StatusCode::BAD_REQUEST, "invalid maxBytes"));
                };
                Some(limit)
            }
        };
        let most = limit.unwrap_or(-1).to_string();
        let read = Command::new(["python3", "-c", READ, &target, &most]);
        let output = self.run(read).await?;
        Ok(match output.code {
            0 => ok(&json!({ "content": trim(&output.stdout) })),
            TOO_LARGE => refuse(
                StatusCode::PAYLOAD_TOO_LARGE,
                &format!("computer file exceeds {most} bytes"),
            ),
            _ => {
                let error = output.failure("file not found");
                refuse(StatusCode::NOT_FOUND, &error.message)
            }
        })
    }

    pub(super) async fn read_files(self) -> Response<Body> {
        let read = self.try_read().await;
        read.unwrap_or_else(|error| failed(StatusCode::BAD_REQUEST, &error))
    }

    pub(super) async fn write_file(mut self) -> Handled {
        let body = self.json()?;
        let file = File::parse(body, self.app.settings.max_file_content)?;
        let write = async {
            self.app.computer(&self.id, &self.who()).await?;
            let target = in_home(&relative(&file.path)?);
            let content = decode(file.content).into();
            let write = self
                .app
                .write_file(&self.id, &target, content, file.executable);
            write.await
        };
        Ok(match write.await {
            Ok(()) => ok(&json!({ "ok": true })),
            Err(error) => failed(StatusCode::BAD_REQUEST, &error),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_as_node_does() {
        let cases: [(&str, &[u8]); 9] = [
            ("YQ==Yg==", b"a"),
            ("YQ=Yg", b"a"),
            ("Y Q=\n=", b"a"),
            ("YWI", b"ab"),
            ("YWI_-", b"ab?"),
            ("Y", b""),
            ("YW*I=", b"ab"),
            ("é", b""),
            ("AP8+/w==", &[0, 255, 62, 255]),
        ];
        for (text, bytes) in cases {
            assert_eq!(decode(text.into()), bytes, "{text:?}");
        }
    }
}
