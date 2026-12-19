use std::collections::HashMap;

const SERIALIZED_MAGIC: &[u8] = b"MP-CANDIDATE-INDEX\0\x01";

/// 订阅候选的紧凑身份与标题索引。
///
/// 该结构只保存候选位置、规范化媒体身份和无身份候选的标题，避免把完整的
/// Python `Context` 图复制到常驻索引中。
#[derive(Debug, Default)]
pub struct CacheCandidateIndex {
    identities: HashMap<String, Vec<u32>>,
    title_rows: Vec<(u32, Vec<String>)>,
}

impl CacheCandidateIndex {
    /// 从候选身份和标题行构建索引。
    pub fn from_rows<I>(rows: I) -> Self
    where
        I: IntoIterator<Item = (Vec<(String, String)>, Vec<String>)>,
    {
        let mut index = Self::default();
        for (position, (identities, titles)) in rows.into_iter().enumerate() {
            let position = position as u32;
            if identities.is_empty() {
                if !titles.is_empty() {
                    index.title_rows.push((position, titles));
                }
                continue;
            }
            for (source, media_id) in identities {
                index
                    .identities
                    .entry(identity_key(&source, &media_id))
                    .or_default()
                    .push(position);
            }
        }
        index
    }

    /// 按媒体身份和可选标题返回原候选顺序的位置。
    pub fn positions(&self, identity: Option<(&str, &str)>, title: &str) -> Vec<usize> {
        let mut positions: Vec<usize> = identity
            .filter(|(source, media_id)| !source.is_empty() && !media_id.is_empty())
            .and_then(|(source, media_id)| self.identities.get(&identity_key(source, media_id)))
            .map(|items| items.iter().map(|item| *item as usize).collect())
            .unwrap_or_default();
        if !title.is_empty() {
            positions.extend(
                self.title_rows
                    .iter()
                    .filter(|(_, titles)| titles.iter().any(|candidate| candidate.contains(title)))
                    .map(|(position, _)| *position as usize),
            );
        }
        positions.sort_unstable();
        positions
    }

    /// 返回索引中保存的身份键数量，用于诊断和单元测试。
    pub fn identity_count(&self) -> usize {
        self.identities.len()
    }

    /// 返回索引中保存的标题兜底行数量，用于诊断和单元测试。
    pub fn title_row_count(&self) -> usize {
        self.title_rows.len()
    }

    /// 将索引编码为独立于 Python 对象的紧凑字节串。
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut output = Vec::new();
        output.extend_from_slice(SERIALIZED_MAGIC);
        write_count(&mut output, self.identities.len());
        for (key, positions) in &self.identities {
            write_bytes(&mut output, key.as_bytes());
            write_count(&mut output, positions.len());
            for position in positions {
                output.extend_from_slice(&position.to_le_bytes());
            }
        }
        write_count(&mut output, self.title_rows.len());
        for (position, titles) in &self.title_rows {
            output.extend_from_slice(&position.to_le_bytes());
            write_count(&mut output, titles.len());
            for title in titles {
                write_bytes(&mut output, title.as_bytes());
            }
        }
        output
    }

    /// 从独立字节串恢复索引，损坏数据返回可读错误而不触发 panic。
    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        let mut reader = ByteReader::new(data);
        if reader.take(SERIALIZED_MAGIC.len()) != Some(SERIALIZED_MAGIC) {
            return Err("候选索引版本标记不匹配".to_string());
        }
        let identity_count = reader.count("身份键")?;
        let mut identities = HashMap::with_capacity(identity_count);
        for _ in 0..identity_count {
            let key = reader.string("身份键")?;
            let positions_count = reader.count("身份位置")?;
            let mut positions = Vec::with_capacity(positions_count);
            for _ in 0..positions_count {
                positions.push(reader.u32("身份位置")?);
            }
            identities.insert(key, positions);
        }
        let title_count = reader.count("标题行")?;
        let mut title_rows = Vec::with_capacity(title_count);
        for _ in 0..title_count {
            let position = reader.u32("标题位置")?;
            let title_count = reader.count("标题数量")?;
            let mut titles = Vec::with_capacity(title_count);
            for _ in 0..title_count {
                titles.push(reader.string("标题")?);
            }
            title_rows.push((position, titles));
        }
        if !reader.is_empty() {
            return Err("候选索引包含未使用的尾部数据".to_string());
        }
        Ok(Self {
            identities,
            title_rows,
        })
    }
}

fn write_count(output: &mut Vec<u8>, value: usize) {
    output.extend_from_slice(&(value as u32).to_le_bytes());
}

fn write_bytes(output: &mut Vec<u8>, value: &[u8]) {
    write_count(output, value.len());
    output.extend_from_slice(value);
}

struct ByteReader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(length)?;
        let value = self.data.get(self.offset..end)?;
        self.offset = end;
        Some(value)
    }

    fn u32(&mut self, label: &str) -> Result<u32, String> {
        let value = self
            .take(4)
            .ok_or_else(|| format!("候选索引缺少{label}数据"))?;
        Ok(u32::from_le_bytes(value.try_into().expect("固定长度切片")))
    }

    fn count(&mut self, label: &str) -> Result<usize, String> {
        let value = self.u32(label)? as usize;
        if value > 1_000_000 {
            return Err(format!("候选索引{label}数量过大"));
        }
        Ok(value)
    }

    fn string(&mut self, label: &str) -> Result<String, String> {
        let length = self.count(label)?;
        let value = self
            .take(length)
            .ok_or_else(|| format!("候选索引缺少{label}内容"))?;
        String::from_utf8(value.to_vec()).map_err(|_| format!("候选索引{label}不是UTF-8"))
    }

    fn is_empty(&self) -> bool {
        self.offset == self.data.len()
    }
}

fn identity_key(source: &str, media_id: &str) -> String {
    let mut key = String::with_capacity(source.len() + media_id.len() + 1);
    key.push_str(source);
    key.push('\0');
    key.push_str(media_id);
    key
}

#[cfg(test)]
mod tests {
    use super::CacheCandidateIndex;

    #[test]
    fn preserves_identity_and_title_positions() {
        let index = CacheCandidateIndex::from_rows([
            (vec![("tmdb".to_string(), "1".to_string())], Vec::new()),
            (Vec::new(), vec!["EXAMPLE SHOW".to_string()]),
            (vec![("tmdb".to_string(), "1".to_string())], Vec::new()),
        ]);

        assert_eq!(index.positions(Some(("tmdb", "1")), ""), vec![0, 2]);
        assert_eq!(index.positions(None, "SHOW"), vec![1]);
        assert_eq!(index.positions(Some(("tmdb", "1")), "SHOW"), vec![0, 1, 2]);
    }

    #[test]
    fn round_trips_compact_bytes() {
        let index = CacheCandidateIndex::from_rows([
            (vec![("tmdb".to_string(), "1".to_string())], Vec::new()),
            (Vec::new(), vec!["EXAMPLE SHOW".to_string()]),
        ]);
        let restored = CacheCandidateIndex::from_bytes(&index.to_bytes()).expect("valid index");
        assert_eq!(restored.positions(Some(("tmdb", "1")), ""), vec![0]);
        assert_eq!(restored.positions(None, "SHOW"), vec![1]);
    }
}
