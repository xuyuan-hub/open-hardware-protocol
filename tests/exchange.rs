use open_hardware_protocol::{Gateway, PROTOCOL, exchange::reply};
use serde_json::{Value, json};
use std::fs;

fn request(name: &str, args: Value) -> Value {
    json!({"protocol":PROTOCOL,"id":uuid::Uuid::new_v4().to_string(),"deadline_ms":chrono::Utc::now().timestamp_millis()+30000,"name":name,"arguments":args})
}

#[test]
fn remote_and_mcp_share_exactly_one_job_and_error_policy() {
    let g = Gateway::simulated().unwrap();
    let mut args: Value = serde_json::from_str::<Value>(include_str!("../examples/calls.json"))
        .unwrap()[0]["arguments"]
        .clone();
    let a = g.call("label_print_v2", &args).unwrap();
    let r = request("label_print_v2", args.clone());
    assert_eq!(reply(&g, &r)["result"], a);
    args["params"]["codes"][0] = "CHANGED".into();
    assert_eq!(
        reply(&g, &request("label_print_v2", args))["error"]["code"],
        "REQUEST_CONFLICT"
    );
    let mut old = r;
    old["deadline_ms"] = 1.into();
    assert_eq!(reply(&g, &old)["error"]["code"], "EXPIRED");
    old["protocol"] = "invalid".into();
    assert_eq!(reply(&g, &old)["error"]["recovery"], "negotiate");
}

#[test]
fn document_checks_run_before_accessing_any_driver() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("print.json");
    let paper = json!({"width_mm":30,"feed_mm":20});
    let config = json!({"protocol":PROTOCOL,"devices":[{"target_id":"label-1","title":"printer","driver":"pdf_printer","permit":["print"],"manufacturer":null,"model":null,"station_id":"desk","location":{"label":"office"},"revision":1,"paper":paper,"queue_env":"INVALID_TEST_QUEUE"}]});
    fs::write(&file, config.to_string()).unwrap();
    let mut args = json!({"request_id":uuid::Uuid::new_v4().to_string(),"target_id":"label-1","revision":1,"params":{"pdf":"JVBERi0x","digest":"0".repeat(64),"paper":paper}});
    let c = request("document_print_v2", args.clone());
    let first = reply(&Gateway::open(Some(&file), true).unwrap(), &c);
    assert_eq!(first["result"]["evidence"], "DOCUMENT_INVALID");
    let g = Gateway::open(Some(&file), true).unwrap();
    assert_eq!(reply(&g, &c), first);
    args["params"]["paper"]["feed_mm"] = 22.into();
    assert_eq!(
        reply(&g, &request("document_print_v2", args))["error"]["code"],
        "INVALID_ARGUMENT"
    );
}
