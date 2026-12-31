"""Find a story's airing in the index and its exact cut points.

The doc time is only a hint: position comes from the headline bar, cut points from
the picture. Rules, measured on finished clips (see README):
  start  SOT: the dissolve out of the studio, plus START_AFTER_DISSOLVE
         live styles: the same dissolve, into the dual-box shot if there is one
  end    the dissolve after the "XX 報導" bar, minus END_BEFORE_DISSOLVE
"""
from __future__ import annotations

import re
import shutil
import subprocess
import tempfile
import unicodedata
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from pathlib import Path

try:
    from rapidfuzz import fuzz as _fuzz
except ImportError:
    _fuzz = None

from .index import Row
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, ffmpeg_timeout, open_range_args
from .sources import style_key

LIVE_STYLES = {"live", "slive", "sl", "4g", "sng", "推播", "推稿標", "連線", "旋風", "閃電", "海神", "dl", "dlive", "直進", "真連", "tel", "電連", "電聯", "d"}
TITLE_HIT = 0.6            # bigram overlap for a confident match (same as the 關鍵 tool)
TITLE_WEAK = 0.45
OCCURRENCE_GAP = 180.0     # hits further apart than this are separate airings
LEAD_WINDOW = 45.0         # how far before the first title hit the anchor may begin
MAX_STORY = 420.0
START_PEAK = 0.20
END_PEAK = 0.06
START_AFTER_DISSOLVE = 0.33
END_BEFORE_DISSOLVE = 0.10
NOISE = re.compile(r"[^\w]|_")
PREFIX = re.compile(r"^(最新|獨家|快訊)》")

# Unambiguous Simplified -> Traditional mapping (excludes ambiguous pairs like 台/臺, 后/後, 里/裡, 干/乾/幹).
_S2T_PAIRS = (
    "报報 导導 闻聞 东東 视視 湾灣 县縣 区區 乡鄉 镇鎮 国國 际際 华華 军軍 战戰 争爭 党黨 议議 会會 员員 "
    "长長 门門 闭閉 开開 关關 线線 现現 场場 连連 续續 专專 题題 独獨 讯訊 录錄 频頻 节節 档檔 气氣 温溫 "
    "风風 电電 车車 马馬 龙龍 凤鳳 飞飛 机機 脑腦 网網 络絡 页頁 图圖 标標 签簽 证證 实實 验驗 学學 产產 "
    "业業 经經 济濟 贸貿 银銀 钱錢 价價 涨漲 买買 卖賣 贵貴 费費 税稅 赔賠 偿償 贷貸 债債 资資 储儲 备備 "
    "积積 极極 态態 势勢 变變 动動 静靜 进進 达達 过過 还還 这這 个個 们們 为為 与與 对對 从從 来來 时時 "
    "间間 点點 岁歲 万萬 亿億 两兩 双雙 几幾 无無 没沒 应應 该該 认認 识識 说說 话話 语語 请請 问問 诉訴 "
    "谈談 论論 讲講 读讀 写寫 记記 访訪 调調 审審 罚罰 检檢 举舉 护護 医醫 药藥 诊診 疗療 险險 难難 灾災 "
    "雾霧 热熱 冻凍 阴陰 断斷 抢搶 厂廠 桥橋 楼樓 铺鋪 厅廳 馆館 园園 庙廟 岛島 边邊 亚亞 欧歐 韩韓 乌烏 "
    "兰蘭 义義 纽紐 总總 统統 处處 课課 队隊 团團 体體 赛賽 赢贏 输輸 奖獎 纪紀 传傳 红紅 蓝藍 黄黃 绿綠 "
    "声聲 响響 乐樂 剧劇 戏戲 丝絲 轰轟 骂罵 赞讚 罢罷 游遊 冲衝 乱亂 闹鬧 盗盜 骗騙 诈詐 瞒瞞 隐隱 泄洩 "
    "旧舊 轻輕 宽寬 浅淺 错錯 坏壞 恶惡 爱愛 惊驚 担擔 忧憂 虑慮 闲閒 咸鹹 鲜鮮 听聽 寻尋 见見 给給 带帶 "
    "弃棄 换換 补補 减減 条條 词詞 书書 纸紙 笔筆 画畫 贴貼 递遞 邮郵 简簡 号號 码碼 称稱 谢謝 帮幫 卫衛 "
    "击擊 杀殺 烧燒 毁毀 烂爛 飘飄 压壓 挤擠 运運 转轉 绕繞 围圍 挡擋 拦攔 归歸 启啟 暂暫 临臨 将將 刚剛 "
    "却卻 虽雖 并並 着著 吗嗎 呗唄 喽嘍 哟喲 莺鶯 鹰鷹 鸽鴿 鸭鴨 鸡雞 鹅鵝 猫貓 猪豬 驴驢 骡騾 狮獅 龟龜 "
    "鱼魚 虾蝦 贝貝 虫蟲 蚁蟻 蝇蠅 树樹 叶葉 麦麥 盐鹽 酱醬 饭飯 汤湯 饺餃 饼餅 裤褲 袜襪 柜櫃 盘盤 剑劍 "
    "枪槍 弹彈 众眾 妈媽 爷爺 孙孫 儿兒 农農 师師 驾駕 驶駛 舰艦 轮輪 轨軌 铁鐵 钢鋼 铜銅 铝鋁 锡錫 砖磚 "
    "阳陽 浊濁 洁潔 净淨 齐齊 绝絕 终終 头頭 脸臉 齿齒 脚腳 肤膚 脉脈 肠腸 肾腎 胆膽 灵靈 梦夢 觉覺 忆憶 "
    "怀懷 托託 夺奪 赏賞 赐賜 赠贈 献獻 筹籌 办辦 许許 虚虛 伪偽 谎謊 谣謠 览覽 观觀 异異 侧側 顶頂 圆圓 "
    "弯彎 稳穩 卧臥 礼禮 遗遺 丢丟 败敗 胜勝 负負 责責 务務 权權 损損 灭滅 丧喪 坟墳 庆慶 欢歡 兴興 奋奮 "
    "吓嚇 骇駭 惧懼 烦煩 恼惱 愤憤 闷悶 惨慘 怜憐 悯憫 顺順 软軟 壮壯 肿腫 胀脹 痒癢 凉涼 灿燦 炉爐 炼煉 "
    "烟煙 严嚴 厉厲 厌厭 厕廁 厢廂 厨廚 参參 叹嘆 吕呂 呐吶 咏詠 哑啞 哒噠 晓曉 哗嘩 唤喚 喷噴 呛嗆 "
    "嘘噓 坚堅 坛壇 坝壩 坠墜 垒壘 堕墮 尘塵 垫墊 墙牆 够夠 云雲 仅僅 优優 伟偉 伦倫 侨僑 侦偵 倾傾 "
    "兹茲 养養 兽獸 冈岡 册冊 况況 凄悽 凑湊 凛凜 凭憑 凯凱 凿鑿 刘劉 则則 创創 删刪 剂劑 劝勸 劳勞 "
    "勋勳 励勵 匀勻 协協 单單 卢盧 叙敘 吴吳 圣聖 奥奧 娱娛 宁寧 宝寶 宾賓 寿壽 尔爾 尴尷 届屆 属屬 "
    "岗崗 岭嶺 峡峽 币幣 广廣 库庫 废廢 张張 弥彌 当當 恒恆 恋戀 惯慣 愿願 懒懶 执執 扩擴 扫掃 扬揚 "
    "扰擾 拥擁 拨撥 挂掛 摆擺 摊攤 摇搖 撑撐 敌敵 数數 斩斬 显顯 晒曬 术術 杂雜 杨楊 杰傑 构構 枫楓 "
    "栈棧 样樣 横橫 樱櫻 残殘 汇匯 汉漢 泪淚 测測 浑渾 浓濃 涌湧 涛濤 渐漸 渔漁 满滿 滥濫 滨濱 滚滾 "
    "潜潛 湿濕 灯燈 环環 监監 竞競 类類 纠糾 约約 级級 纯純 纲綱 纳納 纵縱 纷紛 组組 细細 织織 结結 "
    "绘繪 继繼 维維 综綜 编編 缓緩 缘緣 紧緊 联聯 脱脫 腾騰 艺藝 苏蘇 荣榮 营營 规規 订訂 讨討 训訓 "
    "评評 译譯 诗詩 详詳 误誤 诺諾 谁誰 谋謀 财財 货貨 质質 贪貪 贫貧 购購 贯貫 赖賴 赶趕 赵趙 跃躍 "
    "载載 较較 辅輔 辆輛 辉輝 辈輩 辞辭 辩辯 迁遷 迈邁 远遠 违違 适適 邻鄰 释釋 针針 钦欽 销銷 锁鎖 "
    "锦錦 镜鏡 闪閃 阁閣 阅閱 阵陣 阶階 顾顧 预預 领領 颗顆 额額 饮飲 饰飾 饱飽 骑騎 鲁魯 鸣鳴"
).split()
_S2T_MAP = str.maketrans({p[0]: p[1] for p in _S2T_PAIRS})

_COUNTY_CITY_RE = (
    r"(?:[台臺][北中南東]|新北|桃園|高雄|基隆|新竹|嘉義|苗栗|彰化|南投|雲林|屏東|宜蘭|花蓮|澎湖|金門|連江)[市縣]"
)
_WEATHER_BOX_RE = (
    r"(?:\d+\D{0,2}/\D{0,2}\d+|\d+\s*(?:%|％|°[CFcf]?|℃)|(?:%|％|°[CFcf]?|℃)"
    r"|降雨機率\s*\d*%?|晴時多雲|多雲時晴|陰時多雲|多雲時陰|短暫陣雨|短暫雨)"
)
_CHANNEL_STAMP_RE = r"(?:東森新聞(?:APP)?|51新聞|LIVE|現場連線|即時快報)"
_ADJ_COUNTY_RE = re.compile(
    rf"(?:{_WEATHER_BOX_RE}|{_CHANNEL_STAMP_RE})\s*{_COUNTY_CITY_RE}"
    rf"|{_COUNTY_CITY_RE}\s*(?:{_WEATHER_BOX_RE}|{_CHANNEL_STAMP_RE})",
    re.I,
)
_BAR_NOISE_RE = re.compile(rf"(?:{_WEATHER_BOX_RE}|{_CHANNEL_STAMP_RE})", re.I)


def _strip_bar_noise(text: str) -> str:
    """Strip weather box, adjacent county/city prefixes/suffixes, and channel stamps from OCR bar."""
    t = unicodedata.normalize("NFKC", text).translate(_S2T_MAP)
    while True:
        nxt = _ADJ_COUNTY_RE.sub(" ", t)
        if nxt == t:
            break
        t = nxt
    return _BAR_NOISE_RE.sub(" ", t)


def normalize(text: str) -> str:
    t = unicodedata.normalize("NFKC", text).translate(_S2T_MAP)
    return NOISE.sub("", PREFIX.sub("", t)).lower()


def bigrams(text: str) -> set[str]:
    return {text[i:i + 2] for i in range(len(text) - 1)}


def _partial_ratio(a: str, b: str) -> float:
    if _fuzz is not None:
        return _fuzz.partial_ratio(a, b) / 100.0
    if len(a) == len(b):
        return SequenceMatcher(None, a, b).ratio()
    shorter, longer = (a, b) if len(a) < len(b) else (b, a)
    return max(
        SequenceMatcher(None, shorter, longer[i:i + len(shorter)]).ratio()
        for i in range(len(longer) - len(shorter) + 1)
    )


def similarity(title: str, bar: str) -> float:
    """Combined partial-ratio and bigram similarity between rundown title and OCR bar."""
    a = normalize(title)
    b = normalize(_strip_bar_noise(bar))
    if len(a) < 2 or len(b) < 3:
        return 0.0
    a_bi, b_bi = bigrams(a), bigrams(b)
    if not a_bi or not b_bi:
        return 0.0
    common = len(a_bi & b_bi)
    short_factor = min(1.0, len(b) / min(len(a), 7)) if len(b) < len(a) else 1.0
    bigram_score = max(common / len(a_bi), (common / len(b_bi)) * short_factor)
    partial_score = _partial_ratio(a, b) * short_factor
    return 0.35 * partial_score + 0.65 * bigram_score


@dataclass
class Located:
    found: bool
    start: float = 0.0
    end: float = 0.0
    confidence: str = "none"       # high / medium / low / none
    airings: int = 0
    title_score: float = 0.0
    dual: bool = False
    notes: list[str] = field(default_factory=list)


def scene_peaks(segments: list[Segment], a: float, b: float, crop: str, threshold: float,
                work: Path, ffmpeg: str = DEFAULT_FFMPEG) -> list[tuple[float, float]]:
    """(time, score) of picture changes in [a, b], at full frame rate."""
    args = [ffmpeg, "-hide_banner", "-nostats", *open_range_args(segments, a, b, work, skip_ahead=True, ffmpeg=ffmpeg), "-map", "0:v:0", "-an",
            "-vf", f"bwdif,{crop},scale=320:-2,select='gt(scene,{threshold})',metadata=print:file=-", "-f", "null", "-"]
    out = subprocess.run(
        args, capture_output=True, encoding="utf-8", errors="replace",
        timeout=ffmpeg_timeout(b - a, minimum=60.0, factor=2.0, overhead=30.0, maximum=1800.0),
        creationflags=NO_WINDOW,
    ).stdout
    times = re.findall(r"pts_time:([\d.]+)", out)
    scores = re.findall(r"scene_score=([\d.]+)", out)
    return [(a + float(t), float(s)) for t, s in zip(times, scores)]


def _airings(rows: list[Row], title: str) -> list[tuple[int, float]]:
    """Index of the first title hit of each airing, with its best score."""
    hits = [(i, similarity(title, r.bar)) for i, r in enumerate(rows) if r.bar]
    strong = [h for h in hits if h[1] >= TITLE_HIT] or [h for h in hits if h[1] >= TITLE_WEAK]
    result: list[tuple[int, float]] = []
    last_t = -1e9
    for i, s in strong:
        if rows[i].t - last_t > OCCURRENCE_GAP:
            result.append((i, s))
        else:
            result[-1] = (result[-1][0], max(result[-1][1], s))
        last_t = rows[i].t
    return result


def is_signoff(bar: str) -> bool:
    t = unicodedata.normalize("NFKC", bar).translate(_S2T_MAP)
    return "報導" in t or "報尊" in t or "報專" in t


def locate(rows: list[Row], segments: list[Segment], title: str, style: str = "", hint: float | None = None,
           ffmpeg: str = DEFAULT_FFMPEG) -> Located:
    airings = _airings(rows, title)
    if not airings:
        return Located(False, notes=["畫面標題條找不到這則"])
    if hint is not None:
        airings.sort(key=lambda a: abs(rows[a[0]].t - hint))
    first, score = airings[0]
    result = Located(True, airings=len(airings), title_score=round(score, 2))
    if len(airings) > 1:
        result.notes.append(f"畫面上出現 {len(airings)} 次，取{'最接近文稿時間' if hint is not None else '第一次'}的那次")
    live = style_key(style) in LIVE_STYLES
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        t_hit = rows[first].t

        # Evidence that we are out of the studio: a location tag, the bar's tag gone, or a dual box.
        i = first
        evidence = None
        dual_at = None
        while i < len(rows) and rows[i].t < t_hit + 60:
            r = rows[i]
            if r.dual and dual_at is None:
                dual_at = r.t
            if r.blue_tag or (rows[first].left_tag and not r.left_tag and r.has_bar):
                evidence = r.t
                break
            i += 1
        if live and dual_at is not None and (evidence is None or dual_at <= evidence):
            evidence = dual_at
            result.dual = True
        if evidence is None:
            evidence = t_hit + 6
            result.notes.append("找不到離開棚內的畫面證據，起點可信度低")

        peaks = scene_peaks(segments, max(t_hit - LEAD_WINDOW, evidence - 60), evidence + 0.5,
                            "crop=1920:800:0:0", START_PEAK, work, ffmpeg)
        if peaks:
            # A dissolve spans several frames: take the start of the last run of frames.
            last = peaks[-1][0]
            result.start = last + START_AFTER_DISSOLVE
        else:
            result.start = evidence
            result.notes.append("附近沒有明顯轉場，起點用畫面證據的時間")

        # End: the sign-off bar, then the dissolve back to the studio.
        signoff = None
        j = first
        while j < len(rows) and rows[j].t < result.start + MAX_STORY:
            if rows[j].t > result.start and is_signoff(rows[j].bar):
                signoff = j
                k = j
                while k + 1 < len(rows) and is_signoff(rows[k + 1].bar):
                    k += 1
                signoff = k
                break
            j += 1
        if signoff is not None:
            a, b = rows[signoff].t, rows[signoff].t + 4.0
            bar_peaks = scene_peaks(segments, a, b, "crop=1920:96:0:867", END_PEAK, work, ffmpeg)
            if bar_peaks:
                result.end = bar_peaks[0][0] - END_BEFORE_DISSOLVE
            else:
                result.end = a + 1.5
                result.notes.append("報導字樣後找不到轉場")
            result.confidence = "high"
        else:
            # No sign-off (usual for live shots): follow the bar until it stops being on this story.
            k = first
            last_on = first
            gap = 0
            while k + 1 < len(rows) and rows[k + 1].t < t_hit + MAX_STORY and gap < 6:
                k += 1
                same_block = rows[k].has_bar and not rows[k].dual and rows[k].blue_tag == rows[last_on].blue_tag
                if rows[k].has_bar and (similarity(title, rows[k].bar) >= TITLE_WEAK or same_block):
                    last_on = k
                    gap = 0
                else:
                    gap += 1
            a = rows[last_on].t
            full = scene_peaks(segments, a, a + 6.0, "crop=1920:800:0:0", START_PEAK, work, ffmpeg)
            result.end = (full[0][0] - END_BEFORE_DISSOLVE) if full else a + 1.5
            result.confidence = "low"
            result.notes.append("沒有報導字樣，終點只靠標題條推算")
    if result.end - result.start < 8 or result.end - result.start > MAX_STORY:
        result.confidence = "low"
        result.notes.append(f"長度異常（{result.end - result.start:.1f} 秒）")
    elif score < TITLE_HIT and result.confidence == "high":
        result.confidence = "medium"
        result.notes.append(f"標題相似度只有 {score:.2f}")
    return result
