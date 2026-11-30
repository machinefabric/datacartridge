//! A save run as a host runs it: the cartridge's own process, driven over its
//! frame protocol, so what it answers is what a run receives, the runtime's
//! check of the label the save states included.

use capdag::{handshake, verify_identity, AttributionClass, FlowKey, Frame, FrameReader, FrameType, FrameWriter, HostPolicy, MessageId, NetworkPolicy, SeqAssigner};
use std::process::Stdio;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// What a request came back as.
#[derive(Debug)]
enum Answer {
    /// It succeeded: the label its output stream opened with, and its data.
    Done { label: String, data: Vec<u8> },
    /// It failed: the ERR frame's code, attribution class, message and argument.
    Failed { code: String, class: AttributionClass, message: String, arg_urn: Option<String> },
}

/// The datacartridge process, past its handshake and identity check, with the
/// host's policy sent: ready for a routed request.
struct Cartridge {
    child: Child,
    reader: FrameReader<ChildStdout>,
    writer: FrameWriter<ChildStdin>,
    /// The manifest the cartridge sent in its HELLO.
    manifest: serde_json::Value,
}

impl Cartridge {
    async fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_datacartridge"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .expect("the datacartridge binary starts");
        let mut reader = FrameReader::new(child.stdout.take().expect("piped stdout"));
        let mut writer = FrameWriter::new(child.stdin.take().expect("piped stdin"));
        let hello = handshake(&mut reader, &mut writer).await.expect("the cartridge answers HELLO");
        reader.set_limits(hello.limits);
        writer.set_limits(hello.limits);
        verify_identity(&mut reader, &mut writer).await.expect("the cartridge passes its identity check");
        writer
            .write(&Frame::policy(&HostPolicy::new(NetworkPolicy::Full)))
            .await
            .expect("the policy is sent");
        let manifest = serde_json::from_slice(&hello.manifest).expect("the HELLO manifest is JSON");
        Self { child, reader, writer, manifest }
    }

    /// Run the cap the manifest names `alias` on `content`, given as its one argument.
    async fn save(&mut self, alias: &str, content: &[u8]) -> Answer {
        let cap = self.manifest["cap_groups"]
            .as_array()
            .expect("the manifest has cap groups")
            .iter()
            .flat_map(|group| group["caps"].as_array().expect("a cap group has caps"))
            .find(|cap| cap["aliases"].as_array().is_some_and(|aliases| aliases.iter().any(|a| a == alias)))
            .unwrap_or_else(|| panic!("the manifest has a cap '{alias}'"))
            .clone();
        let urn = cap["urn"].as_str().expect("a cap has a URN");
        let input = cap["args"][0]["media_urn"].as_str().expect("a save takes one argument");
        self.request(urn, input, content).await
    }

    /// Run `cap` on one argument, `media_urn`, whose value is `content`.
    async fn request(&mut self, cap: &str, media_urn: &str, content: &[u8]) -> Answer {
        let id = MessageId::new_uuid();
        let mut seq = SeqAssigner::new();
        let stream = "input".to_string();
        let mut payload = Vec::new();
        ciborium::into_writer(&ciborium::Value::Bytes(content.to_vec()), &mut payload).unwrap();
        let checksum = Frame::compute_checksum(&payload);
        for mut frame in [
            Frame::req(id.clone(), cap, vec![], "application/cbor"),
            Frame::stream_start(id.clone(), stream.clone(), media_urn.to_string(), None),
            Frame::chunk(id.clone(), stream.clone(), 0, payload, 0, checksum),
            Frame::stream_end(id.clone(), stream, 1),
            Frame::end(id.clone(), None),
        ] {
            seq.assign(&mut frame);
            self.writer.write(&frame).await.expect("the request is sent");
        }
        seq.remove(&FlowKey::from_frame(&Frame::end(id.clone(), None)));

        let mut label = None;
        let mut data = Vec::new();
        loop {
            let frame = self
                .reader
                .read()
                .await
                .expect("the cartridge's frames read")
                .expect("the cartridge answers before it closes");
            if frame.id != id {
                continue;
            }
            match frame.frame_type {
                FrameType::StreamStart => label = frame.media_urn.clone(),
                FrameType::Chunk => {
                    let value: ciborium::Value =
                        ciborium::from_reader(&frame.payload.clone().unwrap_or_default()[..]).expect("a chunk is CBOR");
                    match value {
                        ciborium::Value::Text(text) => data.extend(text.into_bytes()),
                        ciborium::Value::Bytes(bytes) => data.extend(bytes),
                        other => panic!("a save's chunk is its file's text, not {other:?}"),
                    }
                }
                FrameType::End => {
                    return Answer::Done { label: label.expect("the output stream opened with a label"), data };
                }
                FrameType::Err => {
                    return Answer::Failed {
                        code: frame.error_code().expect("an ERR names its code").to_string(),
                        class: frame.attribution_class().expect("an ERR names its class"),
                        message: frame.error_message().expect("an ERR says why").to_string(),
                        arg_urn: frame.attribution_arg_urn().expect("an ERR's argument reads").map(str::to_string),
                    };
                }
                _ => {}
            }
        }
    }

    /// Close the cartridge's input, as a host that is done does, and see it exit.
    async fn close(mut self) {
        drop(self.writer);
        let status = self.child.wait().await.expect("the cartridge is waited for");
        assert!(status.success(), "the cartridge exits cleanly once its input closes: {status}");
    }
}

// TEST7315: content that reads back from a save's file as a type outside what
// the cap gives breaks the cap's effect contract: the save states the label it
// reads back as and the runtime refuses it, failing the request as the cap's
// own failure (internal), naming the label. It is never the caller's input.
#[tokio::test]
async fn test7315_a_save_of_content_reading_back_outside_its_output_breaks_its_effect_contract() {
    let mut cartridge = Cartridge::start().await;

    match cartridge.save("save-as-json-record", br#"{"a":1}"#).await {
        Answer::Done { label, data } => {
            assert_eq!(label, "media:enc=utf8;ext=json;fmt=json;record");
            assert_eq!(data, br#"{"a":1}"#, "a record is written unchanged");
        }
        failed => panic!("save-as-json-record writes a JSON record: {failed:?}"),
    }

    for (alias, content, reads_back) in [
        ("save-as-json-record", "[1,2]", "media:enc=utf8;ext=json;fmt=json;list"),
        ("save-as-json-record", r#"[{"a":1}]"#, "media:enc=utf8;ext=json;fmt=json;list;record"),
        ("save-as-yaml-value", "url: x", "media:enc=utf8;ext=yaml;fmt=yaml;record"),
        ("save-as-json-list", r#"{"a":1}"#, "media:enc=utf8;ext=json;fmt=json;record"),
        ("save-as-json-list", "42", "media:enc=utf8;ext=json;fmt=json"),
        ("save-as-yaml-list", "a: 1", "media:enc=utf8;ext=yaml;fmt=yaml;record"),
        ("save-as-ndjson-list-records", "1\n2\n", "media:enc=utf8;ext=ndjson;fmt=ndjson;list"),
    ] {
        match cartridge.save(alias, content.as_bytes()).await {
            Answer::Failed { code, class, message, arg_urn } => {
                assert_eq!(code, "HANDLER_ERROR", "{alias} {content:?}: {message}");
                assert_eq!(class, AttributionClass::Internal, "{alias} {content:?}: {message}");
                assert_eq!(arg_urn, None, "{alias} {content:?}: no argument is at fault: {message}");
                assert!(
                    message.contains(&format!("cannot be labelled '{reads_back}'"))
                        && message.contains("not inside the declared output"),
                    "{alias} {content:?}: the failure names the label refused and why: {message}"
                );
            }
            done => panic!("{alias} {content:?} reads back as '{reads_back}', outside what it gives: {done:?}"),
        }
    }

    cartridge.close().await;
}

// TEST8435: content that does not read back as a file of a save's extension at
// all fails the save itself (HANDLER_ERROR, internal), saying so: the save
// cannot write it as the file it gives. It is never the caller's input.
#[tokio::test]
async fn test8435_a_save_of_content_not_reading_back_as_its_file_fails_as_the_save_itself() {
    let mut cartridge = Cartridge::start().await;

    match cartridge.save("save-as-csv", b"a,b\n1,2").await {
        Answer::Done { label, data } => {
            assert_eq!(label, "media:enc=utf8;ext=csv;fmt=csv;list;record");
            assert_eq!(data, b"a,b\n1,2", "CSV is written unchanged");
        }
        failed => panic!("save-as-csv writes CSV: {failed:?}"),
    }

    match cartridge.save("save-as-csv", &[0xff, 0xfe, b',', b'\n']).await {
        Answer::Failed { code, class, message, arg_urn } => {
            assert_eq!(code, "HANDLER_ERROR", "{message}");
            assert_eq!(class, AttributionClass::Internal, "{message}");
            assert_eq!(arg_urn, None, "no argument is at fault: {message}");
            assert!(message.contains("the content does not read back as a .csv file"), "{message}");
        }
        done => panic!("bytes that are not UTF-8 read back as no .csv file: {done:?}"),
    }

    cartridge.close().await;
}
