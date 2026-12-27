//! transfer 中间数据文件导入端到端集成测试（issue #338）。
//!
//! 用生产代码路径（`TransferHeaderDto` + `TransferWriter`）生成与迁移导出
//! （openapi-to-data / mysql-to-data）产出同构的 `mid.data` fixture，经控制台
//! `POST /rnacos/api/console/transfer/import` 导入，验证配置的 `config_type`
//! 随中间数据文件导入后端到端生效：`GET /rnacos/api/console/v2/config/info`
//! 返回正确的 `configType`（yaml/text/null）且配置内容、MD5 不受影响。

use std::time::Duration;

use rnacos::common::constant::{CONFIG_TREE_NAME, NAMESPACE_TREE_NAME};
use rnacos::config::core::ConfigKey;
use rnacos::config::model::{ConfigHistoryItemDO, ConfigValueDO};
use rnacos::namespace::model::NamespaceDO;
use rnacos::transfer::model::{TransferHeaderDto, TransferRecordDto};
use rnacos::transfer::writer::TransferWriter;
use rnacos::{now_millis_i64, utils::get_md5};
use serde_json::Value;

use crate::common::{TestEnvironment, generate_unique_id, wait_for};

const GROUP: &str = "DEFAULT_GROUP";

/// 构造一条与迁移导出 `build_config_record` 产出同构的配置记录：
/// 默认命名空间（空租户，key 两段 `\x02` 分隔）、当前版本 1 条历史。
fn build_config_record(data_id: &str, content: &str, config_type: Option<&str>) -> TransferRecordDto {
    let key = ConfigKey::new(data_id, GROUP, "");
    let value_do = ConfigValueDO {
        content: Some(content.to_owned()),
        histories: vec![ConfigHistoryItemDO {
            id: Some(0),
            content: Some(content.to_owned()),
            last_time: Some(now_millis_i64()),
            op_user: None,
        }],
        config_type: config_type.map(str::to_owned),
        desc: None,
    };
    TransferRecordDto {
        table_name: Some(CONFIG_TREE_NAME.clone()),
        table_id: 0,
        key: key.build_key().as_bytes().to_vec(),
        value: value_do.to_bytes().expect("encode ConfigValueDO"),
    }
}

/// 构造一条自定义命名空间记录，`type` 与导出路径写入的用户命名空间值一致。
fn build_namespace_record(namespace_id: &str) -> TransferRecordDto {
    let value_do = NamespaceDO {
        namespace_id: Some(namespace_id.to_owned()),
        namespace_name: Some("transfer e2e namespace".to_owned()),
        r#type: Some("2".to_owned()),
    };
    TransferRecordDto {
        table_name: Some(NAMESPACE_TREE_NAME.clone()),
        table_id: 0,
        key: namespace_id.as_bytes().to_vec(),
        value: value_do.to_bytes().expect("encode NamespaceDO"),
    }
}

/// 用 rnacos 公开 API 生成与导出路径产出同构的中间数据文件。
async fn write_mid_data(path: &str, records: Vec<TransferRecordDto>) {
    let mut header = TransferHeaderDto::new(0);
    header.add_name(NAMESPACE_TREE_NAME.clone());
    header.add_name(CONFIG_TREE_NAME.clone());
    let mut writer = TransferWriter::init(path, header)
        .await
        .expect("init transfer writer");
    for record in &records {
        writer.write_record(record).await.expect("write record");
    }
    writer.flush().await.expect("flush transfer writer");
}

/// 查询单条配置并校验 value、md5 与 configType 是否与 fixture 写入一致。
async fn check_config(base: &str, data_id: &str, content: &str, config_type: Option<&str>) -> bool {
    let url = format!(
        "{base}/rnacos/api/console/v2/config/info?dataId={data_id}&group={GROUP}&tenant=public"
    );
    let Ok(resp) = reqwest::get(&url).await else {
        return false;
    };
    let Ok(body) = resp.json::<Value>().await else {
        return false;
    };
    let Some(data) = body.get("data") else {
        return false;
    };
    let value_ok = data.get("value").and_then(Value::as_str) == Some(content);
    let md5_ok = data.get("md5").and_then(Value::as_str) == Some(get_md5(content).as_str());
    let type_ok = match config_type {
        Some(v) => data.get("configType").and_then(Value::as_str) == Some(v),
        None => data
            .get("configType")
            .is_some_and(|v| v.is_null()),
    };
    value_ok && md5_ok && type_ok
}

/// 带配置类型的中间数据文件导入后，配置类型在配置中心端到端生效。
#[tokio::test]
async fn test_transfer_import_config_type_effect() {
    let env = TestEnvironment::new();
    let base = format!("http://{}", env.get_standalone_addr());

    let configs = [
        ("e2e-type.yml", "e2e:\n  transfer: yaml", Some("yaml")),
        ("e2e-type.conf", "e2e transfer text content", Some("text")),
        ("e2e-notype", "e2e transfer no type content", None),
    ];

    let mut records = vec![build_namespace_record(&generate_unique_id("e2e_transfer_ns"))];
    for (data_id, content, config_type) in configs {
        records.push(build_config_record(data_id, content, config_type));
    }

    let fixture_path = std::env::temp_dir().join(format!("{}.data", generate_unique_id("mid")));
    write_mid_data(fixture_path.to_str().unwrap(), records).await;

    let file_bytes = std::fs::read(&fixture_path).expect("read mid.data fixture");
    let _ = std::fs::remove_file(&fixture_path);

    let part = reqwest::multipart::Part::bytes(file_bytes)
        .file_name("mid.data")
        .mime_str("application/octet-stream")
        .unwrap();
    let form = reqwest::multipart::Form::new().part("file", part);
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/rnacos/api/console/transfer/import"))
        .header("import-config", "1")
        .multipart(form)
        .send()
        .await
        .expect("post transfer import");
    assert_eq!(
        resp.status(),
        200,
        "transfer import should return http 200"
    );

    for (data_id, content, config_type) in configs {
        let ok = wait_for(
            || {
                let base = base.clone();
                let data_id = data_id.to_owned();
                let content = content.to_owned();
                async move {
                    check_config(&base, &data_id, &content, config_type).await
                }
            },
            Duration::from_secs(15),
        )
        .await;
        assert!(
            ok,
            "config {data_id} should be imported with configType {config_type:?}"
        );
    }
}
