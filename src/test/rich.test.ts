import { describe, expect, it } from "vitest";
import { capBullets, splitAnswer } from "../lib/rich";

describe("capBullets", () => {
  it("keeps at most five bullets and drops the rest", () => {
    const text = Array.from({ length: 10 }, (_, i) => `- point ${i + 1}`).join("\n");
    const out = capBullets(text);
    expect(out.split("\n")).toEqual(["- point 1", "- point 2", "- point 3", "- point 4", "- point 5"]);
  });

  it("never touches code blocks, even ones full of dashes", () => {
    const text = ["- approach", "```csharp", "- not a bullet", "- still code", "```", "- cost 1", "- cost 2", "- cost 3", "- extra 1", "- extra 2"].join("\n");
    const out = capBullets(text);
    expect(out).toContain("- not a bullet");
    expect(out).toContain("- still code");
    expect(out).toContain("- cost 3");
    expect(out).toContain("extra 1");
    expect(out).not.toContain("extra 2");
  });

  it("drops stray prose after the limit but keeps prose before it", () => {
    const text = "Intro line\n- 1\n- 2\n- 3\n- 4\n- 5\n- 6\nClosing remark";
    expect(capBullets(text)).toBe("Intro line\n- 1\n- 2\n- 3\n- 4\n- 5");
  });

  it("leaves short answers alone", () => {
    expect(capBullets("- a\n- b\n- c")).toBe("- a\n- b\n- c");
  });
});

describe("splitAnswer (real model output that broke the UI)", () => {
  it("does not turn a repeated <<SOURCES>> marker into a chip", () => {
    const raw = "- Abstraction hides complexity.\n- Interface is a contract.\n<<SOURCES>>\nN-Tier architecture and SOLID principles\nVoltrace\n<<SOURCES>>";
    const r = splitAnswer(raw);
    expect(r.sources).toEqual(["N-Tier architecture and SOLID principles", "Voltrace"]);
    expect(r.answer).not.toContain("SOURCES");
  });

  it("removes duplicate evidence lines", () => {
    const r = splitAnswer("- a\n<<SOURCES>>\n- Voltrace\n- Voltrace\n- Hardwin");
    expect(r.sources).toEqual(["Voltrace", "Hardwin"]);
  });

  it("caps a runaway answer while it is still streaming", () => {
    const streamed = ["- one", "- two", "```csharp", "int x = 1;", "```", "- three", "- four", "- five", "- six", "- seven"].join("\n");
    const r = splitAnswer(streamed);
    expect(r.answer).toContain("int x = 1;");
    expect(r.answer).not.toContain("six");
  });

  it("still hides a half-streamed marker", () => {
    expect(splitAnswer("- hello\n<<SOUR").answer).toBe("- hello");
  });
});
