use crate::candidate::CacheCandidateIndex;
use pyo3::prelude::*;
use pyo3::types::{PyList, PyTuple};

/// Python 侧持有的订阅候选紧凑索引句柄。
#[pyclass(module = "moviepilot_rust")]
pub(crate) struct PyCacheCandidateIndex {
    index: CacheCandidateIndex,
}

#[pymethods]
impl PyCacheCandidateIndex {
    /// 按媒体身份和规范化标题返回原候选位置。
    #[pyo3(signature = (source=None, media_id=None, title=""))]
    fn positions(&self, source: Option<&str>, media_id: Option<&str>, title: &str) -> Vec<usize> {
        self.index.positions(source.zip(media_id), title)
    }

    /// 返回已编译身份键数量，供诊断脚本读取。
    fn identity_count(&self) -> usize {
        self.index.identity_count()
    }

    /// 返回标题兜底行数量，供诊断脚本读取。
    fn title_row_count(&self) -> usize {
        self.index.title_row_count()
    }

    /// 返回可持久化到宿主缓存的紧凑索引字节串。
    fn to_bytes(&self) -> Vec<u8> {
        self.index.to_bytes()
    }
}

/// 从 Python 行元组构建订阅候选紧凑索引。
///
/// 每行形如 `(identities, titles)`，其中 identities 是 `(source, media_id)`
/// 元组序列，titles 是已经按宿主规则规范化的标题序列。
#[pyfunction]
pub(crate) fn build_cache_candidate_index(
    py: Python<'_>,
    rows: &Bound<'_, PyList>,
) -> PyResult<Py<PyAny>> {
    let mut parsed_rows = Vec::with_capacity(rows.len());
    for row in rows.iter() {
        let row = row.cast::<PyTuple>()?;
        if row.len() != 2 {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "候选索引行必须包含身份和标题两项",
            ));
        }
        let identity_value = row.get_item(0)?;
        let identity_items = identity_value.cast::<PyList>()?;
        let mut identities = Vec::with_capacity(identity_items.len());
        for item in identity_items.iter() {
            let identity = item.cast::<PyTuple>()?;
            if identity.len() != 2 {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "候选身份必须包含来源和媒体 ID",
                ));
            }
            identities.push((
                identity.get_item(0)?.extract::<String>()?,
                identity.get_item(1)?.extract::<String>()?,
            ));
        }
        let title_value = row.get_item(1)?;
        let title_items = title_value.cast::<PyList>()?;
        let titles = title_items
            .iter()
            .map(|item| item.extract::<String>())
            .collect::<PyResult<Vec<_>>>()?;
        parsed_rows.push((identities, titles));
    }
    Py::new(
        py,
        PyCacheCandidateIndex {
            index: CacheCandidateIndex::from_rows(parsed_rows),
        },
    )
    .map(|value| value.into_any())
}

/// 从宿主缓存中的紧凑字节串恢复订阅候选索引。
#[pyfunction]
pub(crate) fn load_cache_candidate_index(py: Python<'_>, data: &[u8]) -> PyResult<Py<PyAny>> {
    let index =
        CacheCandidateIndex::from_bytes(data).map_err(pyo3::exceptions::PyValueError::new_err)?;
    Py::new(py, PyCacheCandidateIndex { index }).map(|value| value.into_any())
}
