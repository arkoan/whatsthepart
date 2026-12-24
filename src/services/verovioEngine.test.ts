import { describe, expect, it } from "vitest";
import { midiPitchesFromMei } from "./verovioEngine";

describe("hauteurs lues dans le MEI", () => {
  it("tient compte de l'octave et des altérations écrites ou implicites", () => {
    const mei = `
      <note xml:id="a" dur="4" oct="4" pname="c" />
      <note xml:id="b" dur="4" oct="4" pname="f" accid.ges="s" />
      <note xml:id="c" dur="4" oct="3" pname="b"><accid xml:id="x" accid="f" /></note>
      <note xml:id="d" dur="4" oct="5" pname="e"><verse><syl>la</syl></verse><accid accid.ges="f"/></note>
      <rest xml:id="r" dur="4" />`;
    const map = midiPitchesFromMei(mei);
    expect(Object.fromEntries(map)).toEqual({ a: 60, b: 66, c: 58, d: 75 });
  });
});
