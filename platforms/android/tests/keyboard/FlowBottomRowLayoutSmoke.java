package app.msime.android;

import java.util.List;
import app.msime.android.KeyboardActionRow.DesignEntry;
import app.msime.android.KeyboardActionRow.DesignSlot;

public final class FlowBottomRowLayoutSmoke {
    public static void main(String[] args) {
        for (boolean globe : new boolean[] {false, true}) {
            List<DesignEntry> row = FlowBottomRowLayout.entries(globe);
            List<DesignSlot> expected = new java.util.ArrayList<>(List.of(DesignSlot.LAYER,
                DesignSlot.LANGUAGE, DesignSlot.COMMA, DesignSlot.SPACE, DesignSlot.PERIOD,
                DesignSlot.SYMBOL_PANEL, DesignSlot.RETURN));
            if (globe) expected.add(1, DesignSlot.GLOBE);
            check(row.stream().map(DesignEntry::slot).toList().equals(expected), "FlowIME 底行顺序");
            check(Math.abs(row.stream().mapToDouble(DesignEntry::weight).sum() - 10) < 0.00001, "底行总宽不变");
            check(row.stream().allMatch(e -> e.weight() > 0), "无空触摸目标");
            List<DesignEntry> pad = FlowBottomRowLayout.numberPad(KeyboardActionRow.numberPadEntries(
                KeyboardLayout.STANDARD_TOUCH_LAYOUT, globe, false, TouchKeyStyle.Row.STANDARD));
            check(pad.get(pad.size() - 2).slot() == DesignSlot.SYMBOL_PANEL, "数字层符号键在右边");
        }
        checkReferenceGeometry();
        check(FlowBottomRowLayout.usesPreset(KeyboardLayout.STANDARD_TOUCH_LAYOUT, TouchKeyStyle.Row.STANDARD),
            "标准 26 键启用 FlowIME 布局");
        check(!FlowBottomRowLayout.usesPreset(KeyboardLayout.QUANPIN_NINE_KEY_LAYOUT, TouchKeyStyle.Row.STANDARD),
            "不改变九键");
        check(CandidateStripHeightPolicy.designHeightDp(0, true) == 48
            && CandidateStripHeightPolicy.designHeightDp(1, true) == 48
            && CandidateStripHeightPolicy.designHeightDp(2, true) == 62, "候选条高度");
        check(CandidateAppearance.stripChipMinWidthDp(true) == 44, "候选触摸宽度");
        check(SymbolSwipe.arms(SwipeHintPolicy.UP, 14, 1, -20, true)
            && !SymbolSwipe.arms(SwipeHintPolicy.UP, 14, 1, 20, true), "仅上滑触发标点");
        System.out.println("FlowBottomRowLayoutSmoke passed");
    }

    private static int[] edges(List<DesignEntry> row, int width) {
        float[] weights = new float[row.size()];
        for (int i = 0; i < row.size(); i++) weights[i] = row.get(i).weight();
        return KeyCellEdges.edges(weights, width);
    }

    private static void checkReferenceGeometry() {
        int[] observed = {77, 199, 307, 465, 643, 732, 855};
        int inset = 8;
        int inner = 930 - 2 * inset;
        int[] aligned = edges(FlowBottomRowLayout.entries(false), inner);
        int[] old = KeyCellEdges.edges(new float[] {1.5f, 1f, 1f, 3f, 1f, 1f, 1.5f}, inner);
        double previousWorst = 0;
        double worst = 0;
        for (int i = 0; i < observed.length; i++) {
            double center = inset + (aligned[i] + aligned[i + 1]) / 2.0;
            double previousCenter = inset + (old[i] + old[i + 1]) / 2.0;
            worst = Math.max(worst, Math.abs(center - observed[i]));
            previousWorst = Math.max(previousWorst, Math.abs(previousCenter - observed[i]));
        }
        check(worst <= 4 && previousWorst >= 24, "930px 参考图底行中心对齐");
        // 系统地球键只挪 123 / 中英；后五个键不应随输入法列表变化而挪位。
        for (int width : new int[] {914, 1064, 1424}) {
            int[] plain = edges(FlowBottomRowLayout.entries(false), width);
            int[] globe = edges(FlowBottomRowLayout.entries(true), width);
            for (int i = 2; i < plain.length; i++)
                check(plain[i] == globe[i + 1], "地球键不改变标点、空格、符和回车的边");
        }
    }

    private static void check(boolean value, String label) {
        if (!value) throw new AssertionError(label);
    }
}
