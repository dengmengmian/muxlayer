import { describe, it, expect, vi, afterEach } from "vitest";
import {
  render,
  screen,
  fireEvent,
  act,
  cleanup,
} from "@testing-library/react";
import { Bubble, type BubbleType } from "./Bubble";

describe("Bubble", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("keeps long replies open while reading and does not pass double clicks to the pet", () => {
    vi.useFakeTimers();
    const onDone = vi.fn();
    const openChat = vi.fn();
    const { container } = render(
      <div onDoubleClick={openChat}>
        <Bubble
          text={["第一段。", "第二段。", "第三段。"]}
          type="chat"
          onDone={onDone}
          locale="zh"
        />
      </div>
    );
    expect(screen.getByText("1 / 3")).toBeInTheDocument();
    const next = screen.getByRole("button", { name: "下一页" });
    const prev = screen.getByRole("button", { name: "上一页" });
    expect(prev).toBeDisabled();
    fireEvent.click(next);
    expect(screen.getByText("第二段。")).toBeInTheDocument();
    fireEvent.doubleClick(next);
    expect(openChat).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("2 / 3"));
    act(() => vi.advanceTimersByTime(15000));
    expect(onDone).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(next).toBeDisabled();
    expect(screen.getByText("第三段。")).toBeInTheDocument();
    fireEvent.click(prev);
    expect(container.querySelector(".bubble-text")).toHaveTextContent(
      "第二段。"
    );
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("resets the page on a new message and dismisses it on a text click", () => {
    const onDone = vi.fn();
    const { rerender } = render(
      <Bubble
        key="a"
        text={["one", "two"]}
        type="chat"
        onDone={onDone}
        locale="en"
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Next page" }));
    expect(onDone).not.toHaveBeenCalled();
    rerender(
      <Bubble
        key="b"
        text={["new", "reply"]}
        type="chat"
        onDone={onDone}
        locale="en"
      />
    );
    expect(screen.getByText("new")).toBeInTheDocument();
    fireEvent.click(screen.getByText("new"));
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("only shows navigation buttons and keeps selected text available for copying", () => {
    const onDone = vi.fn();
    render(<Bubble text={["第一段", "第二段"]} type="chat" onDone={onDone} />);
    expect(screen.getAllByRole("button")).toHaveLength(2);
    const text = screen.getByText("第一段");
    const selection = window.getSelection()!;
    fireEvent.mouseDown(text, { clientX: 10 });
    selection.selectAllChildren(text);
    fireEvent.mouseUp(text, { clientX: 60 });
    fireEvent.click(text, { clientX: 60 });
    expect(onDone).not.toHaveBeenCalled();
    // 单击行尾空白时，浏览器可能仍保留上次的选区。
    fireEvent.mouseDown(text, { clientX: 100 });
    fireEvent.mouseUp(text, { clientX: 100 });
    fireEvent.click(text, { clientX: 100 });
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("shows each page in order when clicks pass through to other apps", () => {
    vi.useFakeTimers();
    const onDone = vi.fn();
    render(
      <Bubble text={["one", "two"]} type="chat" clickThrough onDone={onDone} />
    );
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    act(() => vi.advanceTimersByTime(10100));
    expect(screen.getByText("two")).toBeInTheDocument();
    expect(onDone).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(10100));
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("still times out short notifications", () => {
    vi.useFakeTimers();
    const onDone = vi.fn();
    render(<Bubble text="ok" type="info" onDone={onDone} />);
    act(() => vi.advanceTimersByTime(4100));
    expect(onDone).toHaveBeenCalledTimes(1);
  });
  it("renders the provided text", () => {
    render(<Bubble text="Hello!" type="chat" onDone={vi.fn()} />);
    expect(screen.getByText("Hello!")).toBeInTheDocument();
  });

  it.each<BubbleType>(["info", "success", "error", "chat"])(
    "renders %s bubbles",
    (type) => {
      render(<Bubble text={`${type} bubble`} type={type} onDone={vi.fn()} />);
      expect(screen.getByText(`${type} bubble`)).toBeInTheDocument();
    }
  );

  it("calls onDone when clicked", () => {
    const onDone = vi.fn();
    render(<Bubble text="Dismiss me" type="info" onDone={onDone} />);
    fireEvent.click(screen.getByText("Dismiss me"));
    expect(onDone).toHaveBeenCalledTimes(1);
  });
});
