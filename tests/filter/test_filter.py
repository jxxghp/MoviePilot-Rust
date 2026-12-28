"""从 MoviePilot 调用方视角验证过滤规则 Rust 扩展。"""

from datetime import datetime, timedelta
from types import SimpleNamespace
from unittest import TestCase

import moviepilot_rust

from tests.metainfo.options import build_options


def _torrent(**kwargs):
    """构造 filter_torrents_fast 可读取属性的轻量种子对象。"""
    defaults = {
        "site_name": "",
        "title": "",
        "description": "",
        "labels": [],
        "size": 0,
        "seeders": 0,
        "downloadvolumefactor": None,
        "pubdate": "",
    }
    defaults.update(kwargs)
    return SimpleNamespace(**defaults)


def _media(**kwargs):
    """构造 filter_torrents_fast 可读取属性的轻量媒体对象。"""
    return SimpleNamespace(**kwargs)


class FilterPublicEntryTest(TestCase):
    """覆盖 MoviePilot 后端同步过来的过滤规则公开入口用例。"""

    def test_filter_rule_parser_matches_boolean_semantics(self):
        """同步后端布尔过滤规则解析用例。"""
        result = moviepilot_rust.parse_filter_rule_fast("HDR & !BLU")

        self.assertEqual(result, [["HDR", "and", ["not", "BLU"]]])

    def test_filter_rule_parser_handles_parentheses_and_or(self):
        """同步后端括号、与、或优先级解析用例。"""
        result = moviepilot_rust.parse_filter_rule_fast("CNSUB & (4K | 1080P) & !BLU")

        self.assertEqual(result, [[["CNSUB", "and", ["4K", "or", "1080P"]], "and", ["not", "BLU"]]])

    def test_filter_torrents_keeps_priority_and_boolean_rule_semantics(self):
        """同步后端优先级和布尔规则过滤用例。"""
        groups = [{"name": "test", "rule_string": "HDR & !BLU > DV"}]
        rule_set = {
            "HDR": {"include": "HDR"},
            "DV": {"include": "DOVI"},
            "BLU": {"include": "BluRay"},
        }
        torrents = [
            _torrent(title="Movie HDR WEB-DL"),
            _torrent(title="Movie DOVI"),
            _torrent(title="Movie HDR BluRay"),
        ]

        result = moviepilot_rust.filter_torrents_fast(groups, torrents, rule_set)

        self.assertEqual(result, [(0, 100), (1, 99)])

    def test_filter_torrents_cnsub_rule_ignores_trailing_file_size_unit(self):
        """CNSUB 规则不应把标题末尾文件大小单位 GB 当成字幕标记。"""
        groups = [{"name": "test", "rule_string": "CNSUB"}]
        rule_set = {
            "CNSUB": {
                "include": [
                    r"[中国國繁简](/|\s|\\|\|)?[繁简英粤]|[英简繁](/|\s|\\|\|)?[中繁简]"
                    r"|繁體|简体|[中国國][字配]|国语|國語|中文|中字|简日|繁日|简繁|繁体"
                    r"|([\s,.-\[])(chs|cht)(|[\s,.-\]])"
                    r"|(?<![a-z0-9])(?<!\d\s)(gb|big5)(?![a-z0-9])"
                ],
                "exclude": [],
            },
        }
        torrents = [
            _torrent(title="Movie 2026 1080p WEB-DL H264 AAC 39.23 GB"),
            _torrent(title="Movie 2026 1080p WEB-DL H264 AAC [GB]"),
            _torrent(title="Movie 2026 1080p WEB-DL H264 AAC [BIG5]"),
        ]

        result = moviepilot_rust.filter_torrents_fast(groups, torrents, rule_set)

        self.assertEqual(result, [(1, 100), (2, 100)])

    def test_filter_torrents_with_trace_reports_rule_details(self):
        """Rust trace 入口应返回 Python 过滤路径可输出的规则明细。"""
        groups = [{"name": "test", "rule_string": "HDR & !BLU > DV"}]
        rule_set = {
            "HDR": {"include": "HDR"},
            "DV": {"include": "DOVI"},
            "BLU": {"include": "BluRay"},
        }
        torrents = [
            _torrent(site_name="Alpha", title="Movie HDR WEB-DL"),
            _torrent(site_name="Beta", title="Movie DOVI"),
            _torrent(site_name="Gamma", title="Movie HDR BluRay"),
        ]

        result, traces = moviepilot_rust.filter_torrents_with_trace_fast(groups, torrents, rule_set)

        self.assertEqual(result, [(0, 100), (1, 99)])
        self.assertIn("种子 Alpha - Movie HDR WEB-DL 优先级为 1", traces)
        self.assertIn("种子 Beta - Movie DOVI 不包含任何项 ['HDR']", traces)
        self.assertIn("种子 Gamma - Movie HDR BluRay 不包含任何项 ['DOVI']", traces)
        self.assertIn("种子 Gamma - Movie HDR BluRay  不匹配 test 过滤规则", traces)

    def test_levels_follow_short_circuit_and_stop_on_first_rejected_group(self):
        """仅追加实际执行的原子判断，保留原组下标以及被淘汰种子的档位。"""
        groups = [
            {"rule_string": "HDR & !BLU > DV"},
            {"rule_string": ""},
            {"rule_string": "FREE | SEED"},
        ]
        rules = {
            "HDR": {"include": "HDR"},
            "BLU": {"include": "BluRay"},
            "DV": {"include": "DOVI"},
            "FREE": {"downloadvolumefactor": 0},
            "SEED": {"seeders": 1},
        }
        torrents = [
            _torrent(title="Movie HDR BluRay"),
            _torrent(title="Movie DOVI", downloadvolumefactor=0),
            _torrent(title="Movie HDR", downloadvolumefactor=1),
        ]
        levels = ["previous"]
        self.assertIs(moviepilot_rust.SUPPORTS_FILTER_LEVELS, True)
        matched = moviepilot_rust.filter_torrents_fast(groups, torrents, rules, levels=levels)

        self.assertEqual(matched, [(1, 100)])
        self.assertEqual(matched, moviepilot_rust.filter_torrents_fast(groups, torrents, rules))
        self.assertEqual(
            levels,
            [
                "previous",
                (0, 0, 1, False, [("HDR", "命中"), ("BLU", "命中")]),
                (0, 0, 2, False, [("DV", "未命中包含条件")]),
                (1, 0, 1, False, [("HDR", "未命中包含条件")]),
                (1, 0, 2, True, [("DV", "命中")]),
                (1, 2, 1, True, [("FREE", "命中")]),
                (2, 0, 1, True, [("HDR", "命中"), ("BLU", "未命中包含条件")]),
                (2, 2, 1, False, [("FREE", "下载计费倍率不符"), ("SEED", "做种人数不足")]),
            ],
        )

    def test_levels_publish_only_after_successful_evaluation(self):
        """命中时跳过低档错误规则，其他候选触发解析失败时不暴露部分明细。"""
        groups = [{"rule_string": "KEEP > ("}]
        rules = {"KEEP": {"include": "Movie"}}
        torrents = [_torrent(title="Movie")]
        levels = []
        result = moviepilot_rust.filter_torrents_fast(groups, torrents, rules, levels=levels)
        self.assertEqual(result, [(0, 100)])
        torrents.append(_torrent(title="Show"))
        with self.assertRaises(ValueError):
            moviepilot_rust.filter_torrents_fast(groups, torrents, rules, levels=levels)
        self.assertEqual(levels, [(0, 0, 1, True, [("KEEP", "命中")])])

    def test_filter_torrents_keeps_lazy_priority_level_parsing(self):
        """同步后端命中高优先级后不解析低优先级坏规则的用例。"""
        result = moviepilot_rust.filter_torrents_fast(
            [{"name": "test", "rule_string": "KEEP > ("}],
            [_torrent(title="Movie")],
            {"KEEP": {"include": "Movie"}},
        )

        self.assertEqual(result, [(0, 100)])

    def test_filter_torrents_keeps_sequential_rule_group_semantics(self):
        """同步后端多个规则组按顺序逐轮过滤的用例。"""
        groups = [
            {"name": "first", "rule_string": "HDR"},
            {"name": "second", "rule_string": "FREE"},
        ]
        rule_set = {
            "HDR": {"include": "HDR"},
            "FREE": {"downloadvolumefactor": 0},
        }
        torrents = [
            _torrent(title="Movie HDR WEB-DL", downloadvolumefactor=0),
            _torrent(title="Movie HDR WEB-DL", downloadvolumefactor=1),
        ]

        result = moviepilot_rust.filter_torrents_fast(groups, torrents, rule_set)

        self.assertEqual(result, [(0, 100)])

    def test_seeders_lower_bound_and_closed_range(self):
        """同步 MoviePilot 的人数边界，保留数字和字符串两种旧下限。"""
        groups = [{"rule_string": "SEED"}]
        for rule, counts, kept in [
            ("1-10", [0, 1, 5, 10, 11], [1, 2, 3]),
            ("0-0", [0, 1, 5], [0]),
            (" 10 - 10 ", [9, 10, 11], [1]),
            (5, [4, 5, 10], [1, 2]),
            ("5", [4, 5, 10], [1, 2]),
        ]:
            with self.subTest(rule=rule):
                torrents = [_torrent(title="Movie", seeders=count) for count in counts]
                result = moviepilot_rust.filter_torrents_fast(groups, torrents, {"SEED": {"seeders": rule}})
                self.assertEqual(result, [(index, 100) for index in kept])

    def test_seeders_trace_distinguishes_both_sides_of_range(self):
        """逐档诊断和调试日志区分人数不足和超过上限，区间两端均命中。"""
        groups = [{"rule_string": "SEED"}]
        torrents = [_torrent(site_name="Alpha", title="Movie", seeders=count) for count in (0, 1, 10, 11)]
        rules = {"SEED": {"seeders": "1 - 10"}}

        result, traces = moviepilot_rust.filter_torrents_with_trace_fast(groups, torrents, rules)

        self.assertEqual(result, [(1, 100), (2, 100)])
        self.assertIn("种子 Alpha - Movie 做种人数 0 低于规则 1 - 10", traces)
        self.assertIn("种子 Alpha - Movie 做种人数 11 高于规则 1 - 10", traces)

        levels = []
        self.assertEqual(moviepilot_rust.filter_torrents_fast(groups, torrents, rules, levels=levels), result)
        self.assertEqual(
            levels,
            [
                (0, 0, 1, False, [("SEED", "做种人数不足")]),
                (1, 0, 1, True, [("SEED", "命中")]),
                (2, 0, 1, True, [("SEED", "命中")]),
                (3, 0, 1, False, [("SEED", "做种人数超过上限")]),
            ],
        )

    def test_invalid_seeders_only_raise_when_evaluated(self):
        """无效区间在实际执行时才报错，避免影响未使用的优先级。"""
        torrents = [_torrent(title="Movie", seeders=5)]
        rules = {"KEEP": {"seeders": 5}, "BAD": {"seeders": "10-1"}}
        result = moviepilot_rust.filter_torrents_fast([{"rule_string": "KEEP > BAD"}], torrents, rules)
        self.assertEqual(result, [(0, 100)])
        with self.assertRaisesRegex(ValueError, "做种人数"):
            moviepilot_rust.filter_torrents_fast([{"rule_string": "BAD"}], torrents, rules)

    def test_size_rules_use_inclusive_mib_per_episode(self):
        """单值和比较规则均包含端点，合集按单集平均字节数匹配。"""
        groups = [{"rule_string": "SIZE"}]
        mib = 1024 * 1024
        for rule, sizes, kept in [
            ("500", [499, 500, 501], [1, 2]),
            (" 500.5 ", [500, 500.5, 501], [1, 2]),
            ("100 - 400", [99, 100, 400, 401], [1, 2]),
            (">500", [499, 500, 501], [1, 2]),
            ("<500", [499, 500, 501], [0, 1]),
            ("5e2", [499, 500, 501], []),
        ]:
            with self.subTest(rule=rule):
                torrents = [_torrent(title="Show S01E01-E02 1080p", size=int(size * 2 * mib)) for size in sizes]
                rules = {"SIZE": {"size_range": rule}}
                result = moviepilot_rust.filter_torrents_fast(groups, torrents, rules)
                self.assertEqual(result, [(index, 100) for index in kept])

    def test_filter_torrents_supports_full_rule_fields(self):
        """同步后端完整规则字段匹配 Rust 入口的用例。"""
        groups = [{"name": "test", "rule_string": "TMDB & LABEL & SIZE & SEED & PUB & SITE"}]
        rule_set = {
            "TMDB": {"tmdb": {"original_language": "zh,cn"}},
            "LABEL": {"include": "官方", "match": ["labels"]},
            "SIZE": {"size_range": "100-400"},
            "SEED": {"seeders": "5"},
            "PUB": {"publish_time": "0-120"},
            "SITE": {"include": "Alpha", "match": ["site_name"]},
        }
        torrent = _torrent(
            site_name="Alpha",
            title="Show S01E01-E02 1080p",
            labels=["官方"],
            size=600 * 1024 * 1024,
            seeders=8,
            pubdate=(datetime.now() - timedelta(minutes=30)).strftime("%Y-%m-%d %H:%M:%S"),
        )
        media = _media(original_language="zh")

        result = moviepilot_rust.filter_torrents_fast(
            groups,
            [torrent],
            rule_set,
            media,
            build_options(),
        )

        self.assertEqual(result, [(0, 100)])
