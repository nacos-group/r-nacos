use std::sync::Arc;

lazy_static::lazy_static! {
    pub(crate) static ref CONFIG_TYPE_TEXT: Arc<String> =  Arc::new("text".to_string());
    pub(crate) static ref CONFIG_TYPE_JSON: Arc<String> =  Arc::new("json".to_string());
    pub(crate) static ref CONFIG_TYPE_XML: Arc<String> =  Arc::new("xml".to_string());
    pub(crate) static ref CONFIG_TYPE_YAML: Arc<String> =  Arc::new("yaml".to_string());
    pub(crate) static ref CONFIG_TYPE_HTML: Arc<String> =  Arc::new("html".to_string());
    pub(crate) static ref CONFIG_TYPE_PROPERTIES: Arc<String> =  Arc::new("properties".to_string());
    pub(crate) static ref CONFIG_TYPE_TOML: Arc<String> =  Arc::new("toml".to_string());
}

//html media type
pub(crate) const MEDIA_TYPE_TEXT_PLAIN: &str = "text/plain;charset=UTF-8";
pub(crate) const MEDIA_TYPE_TEXT_HTML: &str = "text/html;charset=UTF-8";
pub(crate) const MEDIA_TYPE_APPLICATION_JSON: &str = "application/json;charset=UTF-8";
pub(crate) const MEDIA_TYPE_APPLICATION_XML: &str = "application/xml;charset=UTF-8";

#[derive(Debug, Eq, PartialEq, Clone, Hash, Default)]
pub enum ConfigType {
    #[default]
    Text,
    Json,
    Xml,
    Yaml,
    Html,
    Properties,
    Toml,
}

impl ConfigType {
    ///
    /// 根据类型值获取类型
    ///
    pub fn new_by_value(v: &str) -> Self {
        match v.to_lowercase().as_str() {
            "json" => Self::Json,
            "xml" => Self::Xml,
            "yml" => Self::Yaml,
            "yaml" => Self::Yaml,
            "html" => Self::Html,
            "toml" => Self::Toml,
            "properties" => Self::Properties,
            _ => Self::Text,
        }
    }

    ///
    /// 获取类型对应值，储存到配置中心内存前统一使用此函数获取的值；
    /// 多个配置的类型值使用同一块地址，可节省内存；
    pub fn get_value(&self) -> Arc<String> {
        match self {
            ConfigType::Text => CONFIG_TYPE_TEXT.clone(),
            ConfigType::Json => CONFIG_TYPE_JSON.clone(),
            ConfigType::Xml => CONFIG_TYPE_XML.clone(),
            ConfigType::Yaml => CONFIG_TYPE_YAML.clone(),
            ConfigType::Html => CONFIG_TYPE_HTML.clone(),
            ConfigType::Properties => CONFIG_TYPE_PROPERTIES.clone(),
            ConfigType::Toml => CONFIG_TYPE_TOML.clone(),
        }
    }

    ///
    /// 依据 data_id 的文件后缀推断配置类型；
    /// 后缀不可识别返回 text，无后缀(不含 `.` 或以 `.` 结尾)返回 None；
    /// zip 导入与迁移导出共用此实现，保证类型推断规则一致。
    pub fn detect_by_data_id(data_id: &str) -> Option<Arc<String>> {
        if let Some(pos) = data_id.rfind('.') {
            let suffix = &data_id[pos + 1..];
            if !suffix.is_empty() {
                return Some(Self::new_by_value(suffix).get_value());
            }
        }
        None
    }

    ///
    /// 获取类型对应媒介类型
    ///
    pub fn get_media_type(&self) -> &'static str {
        match self {
            ConfigType::Text => MEDIA_TYPE_TEXT_PLAIN,
            ConfigType::Json => MEDIA_TYPE_APPLICATION_JSON,
            ConfigType::Xml => MEDIA_TYPE_APPLICATION_XML,
            ConfigType::Yaml => MEDIA_TYPE_TEXT_PLAIN,
            ConfigType::Html => MEDIA_TYPE_TEXT_HTML,
            ConfigType::Properties => MEDIA_TYPE_TEXT_PLAIN,
            ConfigType::Toml => MEDIA_TYPE_TEXT_PLAIN,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::raft::cluster::model::SetConfigReq;
    use std::sync::Arc;

    use super::*;

    /// 表驱动验证 data_id 后缀到配置类型的完整映射，并确认 zip 导入入口结果一致
    #[test]
    fn test_detect_by_data_id() {
        let test_cases = [
            ("application.yml", Some("yaml")),
            ("application.yaml", Some("yaml")),
            ("service.json", Some("json")),
            ("jdbc.properties", Some("properties")),
            ("logback.xml", Some("xml")),
            ("rule.toml", Some("toml")),
            ("page.html", Some("html")),
            ("app.conf", Some("text")),
            ("APP.YML", Some("yaml")),
            ("a.b.yml", Some("yaml")),
            ("app", None),
            ("app.", None),
        ];
        for (data_id, expected) in test_cases {
            let detected = ConfigType::detect_by_data_id(data_id);
            let detected_value = detected.as_ref().map(|e| e.as_ref().to_owned());
            assert_eq!(
                detected_value,
                expected.map(|e| e.to_owned()),
                "data_id: {data_id}"
            );
            let zip_detected = SetConfigReq::detect_config_type(Arc::new(data_id.to_owned()));
            assert_eq!(detected, zip_detected, "data_id: {data_id}");
        }
    }
}
