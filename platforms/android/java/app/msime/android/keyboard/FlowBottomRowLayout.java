package app.msime.android;

import java.util.ArrayList;
import java.util.List;
import app.msime.android.KeyboardActionRow.DesignEntry;
import app.msime.android.KeyboardActionRow.DesignSlot;

/** FlowIME 的默认 26 键布局。键序和宽度独立于渲染控件，后续可替换为用户保存的布局。 */
public final class FlowBottomRowLayout {
    private FlowBottomRowLayout() {}

    public static boolean active(int layout, TouchKeyStyle.Row style) {
        return AppEdition.current().isFlow() && usesPreset(layout, style);
    }

    public static boolean usesPreset(int layout, TouchKeyStyle.Row style) {
        return layout == KeyboardLayout.STANDARD_TOUCH_LAYOUT && style == TouchKeyStyle.Row.STANDARD;
    }

    // 参考图宽 930 px。字母中心间距约 91.4 px，与两侧各约 8 px 内缩的现有字母网格吻合。
    // 底行看不见键帽边界：用可见键面中心反推一组连续格的边，而不是把字形宽度当点击区域。
    // 参考格边 x：8 | 140 | 264 | 344 | 592 | 688 | 782 | 922。
    static final int REFERENCE_INNER_WIDTH = 914;

    private static DesignEntry referenceEntry(DesignSlot slot, int span) {
        return new DesignEntry(slot, span * KeyboardActionRow.ROW_SHARES / REFERENCE_INNER_WIDTH);
    }

    /** 系统真正需要地球键时，从左侧两个功能键分宽，保持两个标点、空格、符和回车不动。 */
    public static List<DesignEntry> entries(boolean globe) {
        List<DesignEntry> row = new ArrayList<>();
        row.add(referenceEntry(DesignSlot.LAYER, globe ? 85 : 132));
        if (globe) row.add(referenceEntry(DesignSlot.GLOBE, 80));
        row.add(referenceEntry(DesignSlot.LANGUAGE, globe ? 91 : 124));
        row.add(referenceEntry(DesignSlot.COMMA, 80));
        row.add(referenceEntry(DesignSlot.SPACE, 248));
        row.add(referenceEntry(DesignSlot.PERIOD, 96));
        row.add(referenceEntry(DesignSlot.SYMBOL_PANEL, 94));
        row.add(referenceEntry(DesignSlot.RETURN, 140));
        return List.copyOf(row);
    }

    /** 数字九宫格保留数字/空格原宽度及相对顺序，只按默认底栏重新排列功能键。 */
    public static List<DesignEntry> numberPad(List<DesignEntry> entries) {
        List<DesignEntry> row = new ArrayList<>();
        append(row, entries, DesignSlot.LAYER);
        append(row, entries, DesignSlot.GLOBE);
        append(row, entries, DesignSlot.LANGUAGE);
        for (DesignEntry entry : entries)
            if (entry.slot() == DesignSlot.ZERO || entry.slot() == DesignSlot.SPACE) row.add(entry);
        append(row, entries, DesignSlot.SYMBOL_PANEL);
        append(row, entries, DesignSlot.RETURN);
        return row.size() == entries.size() ? List.copyOf(row) : entries;
    }

    private static void append(List<DesignEntry> row, List<DesignEntry> entries, DesignSlot slot) {
        for (DesignEntry entry : entries)
            if (entry.slot() == slot) row.add(entry);
    }
}
