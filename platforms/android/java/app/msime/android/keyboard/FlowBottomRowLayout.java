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

    /** 空格吸收剩余宽度；系统需要地球键时保留其入口。 */
    public static List<DesignEntry> entries(boolean globe) {
        List<DesignEntry> row = new ArrayList<>();
        row.add(new DesignEntry(DesignSlot.LAYER, KeyboardActionRow.DESIGN_LAYER_WEIGHT));
        if (globe) row.add(new DesignEntry(DesignSlot.GLOBE, KeyboardActionRow.DESIGN_GLOBE_WEIGHT));
        row.add(new DesignEntry(DesignSlot.LANGUAGE, KeyboardActionRow.DESIGN_LANGUAGE_WEIGHT));
        row.add(new DesignEntry(DesignSlot.COMMA, KeyboardActionRow.DESIGN_PUNCTUATION_WEIGHT));
        row.add(new DesignEntry(DesignSlot.SPACE, globe ? 2f : 3f));
        row.add(new DesignEntry(DesignSlot.PERIOD, KeyboardActionRow.DESIGN_PUNCTUATION_WEIGHT));
        row.add(new DesignEntry(DesignSlot.SYMBOL_PANEL, KeyboardActionRow.DESIGN_SYMBOL_PANEL_WEIGHT));
        row.add(new DesignEntry(DesignSlot.RETURN, KeyboardActionRow.DESIGN_RETURN_WEIGHT));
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
