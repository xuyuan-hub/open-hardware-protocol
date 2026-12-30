//! MQTT frames used by the loopback broker tests.
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpStream,
};
pub fn packet(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut byte = [0];
    s.read_exact(&mut byte).unwrap();
    let kind = byte[0];
    let mut size = 0;
    for i in 0..4 {
        s.read_exact(&mut byte).unwrap();
        size |= usize::from(byte[0] & 127) << (7 * i);
        if byte[0] < 128 {
            break;
        }
    }
    let mut data = vec![0; size];
    s.read_exact(&mut data).unwrap();
    (kind, data)
}
pub fn publish(s: &mut TcpStream, topic: &[u8], retained: bool, v: &Value) {
    let mut data = (topic.len() as u16).to_be_bytes().to_vec();
    data.extend(topic);
    data.extend(v.to_string().bytes());
    let mut header = vec![if retained { 0x31 } else { 0x30 }];
    let mut n = data.len();
    while n >= 128 {
        header.push(128 + (n % 128) as u8);
        n /= 128;
    }
    header.push(n as u8);
    header.extend(data);
    s.write_all(&header).unwrap();
}
