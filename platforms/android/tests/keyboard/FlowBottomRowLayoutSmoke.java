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
            check(row.stream().mapToDouble(DesignEntry::weight).sum() == 10, "底行总宽不变");
            check(row.stream().allMatch(e -> e.weight() > 0), "无空触摸目标");
            List<DesignEntry> pad = FlowBottomRowLayout.numberPad(KeyboardActionRow.numberPadEntries(
                KeyboardLayout.STANDARD_TOUCH_LAYOUT, globe, false, TouchKeyStyle.Row.STANDARD));
            check(pad.get(pad.size() - 2).slot() == DesignSlot.SYMBOL_PANEL, "数字层符号键在右边");
        }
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

    private static void check(boolean value, String label) {
        if (!value) throw new AssertionError(label);
    }
}
