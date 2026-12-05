"""验证 Rust MetaInfo 入口对内容变体（content_variant）的原生识别与自定义规则。"""

import unittest

import moviepilot_rust

from tests.metainfo.options import build_options


class TestContentVariant(unittest.TestCase):
    """验证标题与路径解析入口中的内容变体识别及误判防护。"""

    def test_builtin_variety_variants(self):
        """内置规则应识别综艺变体，并排除片名、平台名与发布组的误判。"""
        cases = [
            ("奔跑吧.Keep.Running.S10E01.2026.2160p.WEB-DL.H265.DDP2.0-ADWeb.mkv", None),
            ("奔跑吧.加更.Keep.Running.S10E01.Plus.2026.2160p.WEB-DL.H265.DDP2.0-ADWeb.mkv", "Plus"),
            ("奔跑吧.纯享.Keep.Running.S10E01.Pure.2026.2160p.WEB-DL.H265.DDP2.0-ADWeb.mkv", "Pure"),
            ("奔跑吧.跑男的料.Keep.Running.S10E01.Extra.2026.2160p.WEB-DL.H265.DDP2.0-ADWeb.mkv", "Extra"),
            ("后会友期抢鲜.I.Miss.You.S01E04Preview.2026.1080p.MGTV.WEB-DL.H265.AAC-ADWeb.mkv", "Preview"),
            (
                "[20261023][后会友期 加更版 第01期].I.Miss.You.Extra.Version.2026.S01E01.2160p.WEB-DL.H264.AAC-UBWEB.mp4",
                "Plus",
            ),
            (
                "音乐缘计划.歌手集结.Melody.Journey.S03E03.Gathering.2026.2160p.iQIYI.WEB-DL.H265.DDP2.0-ADWeb.mkv",
                "Gathering",
            ),
            ("Call Me By Fire S06E06 Viewing Room 2026 2160p WEB-DL H.265 AAC 2.0-ADWeb", "ViewingRoom"),
            ("Call Me By Fire 2026 S06E14 Warm-Up 2160p WEB-DL H.265 AAC 2.0-ADWeb", "WarmUp"),
            (
                "[哈哈哈哈哈 第四季 村超特辑].Ha.Ha.Ha.Ha.Ha.Special.2024.S04E01.WEB-DL.4K.EDR.HEVC.AAC-CMCTV.mp4",
                "Special",
            ),
            ("Special.Ops.Lioness.S01E01.2160p.PMTP.WEB-DL.DDP5.1.Atmos.H.265-NTb.mkv", None),
            ("Pure.2019.S01E01.1080p.WEB-DL.H264-GROUP.mkv", None),
            ("River.of.No.Return.S01E01.2026.2160p.IQ.WEB-DL.H.265.AAC.2.0-Pure@UBWEB.mkv", None),
            ("Lanterns.S01E04.2160p.HBOMax.WEB-DL.DDP5.1.Atmos.HDR10Plus.H.265-CHDWEB.mkv", None),
            ("Andor.S02E01.2160p.Disney.Plus.WEB-DL.DDP5.1.H.265-FLUX.mkv", None),
            ("我与超人的冒险 S03E03 1080p.WOW Presents Plus.WEB-DL.H264.AAC 2.0.mkv", None),
            (
                "What a Wonderful World S01E07 2025 2160p WEB-DL DDP5.1 H265-Pure@HDSWEB [在人间 第07集 | 【去头尾广告纯享版】]",
                None,
            ),
            ("The.Lincoln.Lawyer.S03E02.Special.Circumstances.2160p.NF.WEB-DL.H.265-CHDWEB.mkv", None),
        ]
        options = build_options()
        for title, expected in cases:
            with self.subTest(title=title):
                parsed = moviepilot_rust.parse_metainfo_fast(title, None, options)
                self.assertEqual(parsed["content_variant"], expected)

    def test_custom_content_variant_rules_and_path_merge(self):
        """自定义规则安全忽略无效正则，路径解析保留识别出的内容变体。"""
        options = build_options()
        options["content_variant_rules"] = ["[invalid(", "万事屋 => House"]
        parsed = moviepilot_rust.parse_metainfo_fast(
            "开始推理吧.万事屋.The.Truth.S03E03.2025.2160p.WEB-DL-ADWeb.mkv",
            None,
            options,
        )
        self.assertEqual(parsed["content_variant"], "House")

        path_parsed = moviepilot_rust.parse_metainfo_path_fast(
            "/media/奔跑吧 (2014)/Season 14/奔跑吧 S14E01 2160p.WEB-DL.x265.DDP 2.0.Pure-ADWeb.mkv",
            build_options(),
        )
        self.assertEqual(path_parsed["content_variant"], "Pure")
