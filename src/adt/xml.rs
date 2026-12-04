use regex::{Captures, Regex};
use std::collections::HashMap;
use std::sync::OnceLock;

static DEC_ENTITY_RE: OnceLock<Regex> = OnceLock::new();
static HEX_ENTITY_RE: OnceLock<Regex> = OnceLock::new();
static ATTR_RE: OnceLock<Regex> = OnceLock::new();
static DP_COLUMNS_RE: OnceLock<Regex> = OnceLock::new();
static DP_METADATA_RE: OnceLock<Regex> = OnceLock::new();
static DP_DATA_RE: OnceLock<Regex> = OnceLock::new();

/// Decodes common XML named and numeric character references, decoding `&amp;` last
/// so sequences such as `&amp;lt;` are not double-unescaped.
pub fn unescape_xml(s: &str) -> String {
    let mut out = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&ndash;", "\u{2013}")
        .replace("&mdash;", "\u{2014}")
        .replace("&nbsp;", "\u{00A0}");

    let dec_re = DEC_ENTITY_RE
        .get_or_init(|| Regex::new(r"&#(\d+);").expect("decimal entity regex must compile"));
    out = dec_re
        .replace_all(&out, |caps: &Captures| {
            caps.get(1)
                .and_then(|m| m.as_str().parse::<u32>().ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();

    let hex_re = HEX_ENTITY_RE.get_or_init(|| {
        Regex::new(r"&#[xX]([0-9a-fA-F]+);").expect("hex entity regex must compile")
    });
    out = hex_re
        .replace_all(&out, |caps: &Captures| {
            caps.get(1)
                .and_then(|m| u32::from_str_radix(m.as_str(), 16).ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();

    out.replace("&amp;", "&")
}

/// Escapes a string for safe inclusion inside a double- or single-quoted XML attribute.
pub fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Parses XML element attributes into a map keyed by local attribute name
/// (stripping optional namespace prefixes such as `adtcore:name="..."` -> `"name"`).
pub fn parse_attributes(attr_text: &str) -> HashMap<String, String> {
    let re = ATTR_RE.get_or_init(|| {
        Regex::new(r#"([A-Za-z_][\w.:-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("attribute regex must compile")
    });
    let mut map = HashMap::new();
    for caps in re.captures_iter(attr_text) {
        let raw_key = &caps[1];
        let local_key = raw_key.rsplit(':').next().unwrap_or(raw_key).to_string();
        let raw_val = caps
            .get(2)
            .or_else(|| caps.get(3))
            .map(|m| m.as_str())
            .unwrap_or("");
        map.insert(local_key, unescape_xml(raw_val));
    }
    map
}

/// Parses SAP ADT `datapreview` column-oriented XML into row-oriented maps with uppercased column keys.
///
/// Matches both `<dataPreview:data>val</dataPreview:data>` and self-closing `<dataPreview:data/>`
/// in a single pass so empty cells never shift subsequent row values out of alignment.
pub fn parse_datapreview_xml(xml: &str) -> Vec<HashMap<String, String>> {
    let cols_re = DP_COLUMNS_RE.get_or_init(|| {
        Regex::new(r"(?s)<(?:[A-Za-z_][\w-]*:)?columns\b[^>]*>(.*?)</(?:[A-Za-z_][\w-]*:)?columns>")
            .expect("columns regex must compile")
    });
    let meta_re = DP_METADATA_RE.get_or_init(|| {
        Regex::new(r#"<(?:[A-Za-z_][\w-]*:)?metadata\b((?:[^>"']|"[^"]*"|'[^']*')*?)/?>"#)
            .expect("metadata regex must compile")
    });
    let data_re = DP_DATA_RE.get_or_init(|| {
        Regex::new(
            r#"(?s)<(?:[A-Za-z_][\w-]*:)?data\b(?:[^>"']|"[^"]*"|'[^']*')*?(?:/>|>(.*?)</(?:[A-Za-z_][\w-]*:)?data>)"#,
        )
        .expect("data regex must compile")
    });

    let mut columns: Vec<(String, Vec<String>)> = Vec::new();

    for (idx, col_caps) in cols_re.captures_iter(xml).enumerate() {
        let col_body = &col_caps[1];
        let col_name = meta_re
            .captures(col_body)
            .and_then(|mc| parse_attributes(&mc[1]).remove("name"))
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_else(|| format!("COL_{idx}"));

        let mut values = Vec::new();
        for data_caps in data_re.captures_iter(col_body) {
            let val = data_caps
                .get(1)
                .map(|m| unescape_xml(m.as_str()))
                .unwrap_or_default();
            values.push(val);
        }

        columns.push((col_name, values));
    }

    let row_count = columns.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(row_count);
    for row_idx in 0..row_count {
        let mut row = HashMap::with_capacity(columns.len());
        for (col_name, vals) in &columns {
            let cell = vals.get(row_idx).cloned().unwrap_or_default();
            row.insert(col_name.clone(), cell);
        }
        rows.push(row);
    }
    rows
}

/// Extracts and unescapes the text content of the first element matching `local_name`
/// (with optional XML namespace prefix).
pub fn extract_tag_text(xml: &str, local_name: &str) -> Option<String> {
    let escaped = regex::escape(local_name);
    let pattern = format!(
        r#"(?s)<(?:[A-Za-z_][\w-]*:)?{escaped}\b(?:[^>"']|"[^"]*"|'[^']*')*>(.*?)</(?:[A-Za-z_][\w-]*:)?{escaped}>"#
    );
    let re = Regex::new(&pattern).ok()?;
    re.captures(xml)
        .and_then(|caps| caps.get(1))
        .map(|m| unescape_xml(m.as_str().trim()))
}

/// Finds all elements matching `local_name` (self-closing or open tags) and parses their attributes.
pub fn find_elements_attrs(xml: &str, local_name: &str) -> Vec<HashMap<String, String>> {
    let escaped = regex::escape(local_name);
    let pattern = format!(r#"<(?:[A-Za-z_][\w-]*:)?{escaped}\b((?:[^>"']|"[^"]*"|'[^']*')*?)/?>"#);
    let Ok(re) = Regex::new(&pattern) else {
        return Vec::new();
    };
    re.captures_iter(xml)
        .map(|caps| parse_attributes(&caps[1]))
        .collect()
}

/// Finds all elements matching `local_name` and returns `(attributes, inner_body)` pairs.
pub fn find_elements_with_body(
    xml: &str,
    local_name: &str,
) -> Vec<(HashMap<String, String>, String)> {
    let escaped = regex::escape(local_name);
    let pattern = format!(
        r#"(?s)<(?:[A-Za-z_][\w-]*:)?{escaped}\b((?:[^>"']|"[^"]*"|'[^']*')*?)(?:/>|>(.*?)</(?:[A-Za-z_][\w-]*:)?{escaped}>)"#
    );
    let Ok(re) = Regex::new(&pattern) else {
        return Vec::new();
    };
    re.captures_iter(xml)
        .map(|caps| {
            let attrs = parse_attributes(&caps[1]);
            let body = caps
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            (attrs, body)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_named_and_numeric_entities_with_amp_last() {
        let input = "&lt;a title=&quot;x &amp; y&quot;&gt;&#123;&#x1F;&ndash;&mdash;&nbsp;&apos;ok&apos;&amp;lt;&lt;/a&gt;";
        let decoded = unescape_xml(input);
        assert_eq!(
            decoded,
            "<a title=\"x & y\">{\u{1F}\u{2013}\u{2014}\u{00A0}'ok'&lt;</a>"
        );
    }

    #[test]
    fn escapes_xml_attributes() {
        assert_eq!(
            escape_xml_attr(r#"a & b < c > d "e" 'f'"#),
            "a &amp; b &lt; c &gt; d &quot;e&quot; &apos;f&apos;"
        );
    }

    #[test]
    fn parses_namespaced_and_plain_attributes() {
        let attrs = parse_attributes(
            r#" adtcore:name="ZTEST" adtcore:type='PROG/P' description="A &amp; B" "#,
        );
        assert_eq!(attrs.get("name").map(String::as_str), Some("ZTEST"));
        assert_eq!(attrs.get("type").map(String::as_str), Some("PROG/P"));
        assert_eq!(attrs.get("description").map(String::as_str), Some("A & B"));
    }

    #[test]
    fn parses_datapreview_without_shifting_on_self_closing_cells() {
        let xml = r#"
        <dataPreview:tableData xmlns:dataPreview="http://www.sap.com/adt/dataPreview">
          <dataPreview:columns>
            <dataPreview:metadata dataPreview:name="carrid"/>
            <dataPreview:dataSet>
              <dataPreview:data>AA</dataPreview:data>
              <dataPreview:data>LH</dataPreview:data>
              <dataPreview:data>UA</dataPreview:data>
            </dataPreview:dataSet>
          </dataPreview:columns>
          <dataPreview:columns>
            <dataPreview:metadata dataPreview:name="remark"/>
            <dataPreview:dataSet>
              <dataPreview:data/>
              <dataPreview:data>Fast &amp; Direct</dataPreview:data>
              <dataPreview:data />
            </dataPreview:dataSet>
          </dataPreview:columns>
        </dataPreview:tableData>
        "#;

        let rows = parse_datapreview_xml(xml);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["CARRID"], "AA");
        assert_eq!(rows[0]["REMARK"], "");
        assert_eq!(rows[1]["CARRID"], "LH");
        assert_eq!(rows[1]["REMARK"], "Fast & Direct");
        assert_eq!(rows[2]["CARRID"], "UA");
        assert_eq!(rows[2]["REMARK"], "");
    }

    #[test]
    fn extracts_tag_text_with_optional_prefix() {
        let xml = r#"<asx:abap><asx:values><LOCK_HANDLE>ABC123&amp;4</LOCK_HANDLE></asx:values></asx:abap>"#;
        assert_eq!(
            extract_tag_text(xml, "LOCK_HANDLE").as_deref(),
            Some("ABC123&4")
        );
        assert_eq!(extract_tag_text("<LOCK_HANDLE/>", "LOCK_HANDLE"), None);
    }
}
