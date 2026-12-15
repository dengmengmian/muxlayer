// 现在有几个表单带着没保存的修改。退出应用时要靠它决定问不问。
import { create } from "zustand";

interface UnsavedStore {
  count: number;
  /// 登记一个有改动的表单，返回取消登记的函数。
  hold: () => () => void;
}

export const useUnsaved = create<UnsavedStore>()((set) => ({
  count: 0,
  hold: () => {
    set((state) => ({ count: state.count + 1 }));
    return () => set((state) => ({ count: state.count - 1 }));
  },
}));
