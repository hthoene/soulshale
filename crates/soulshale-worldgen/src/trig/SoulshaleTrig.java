// The helper behind `soulshale_worldgen::java_trig::JavaTrig`: answers `Math.sin`/`Math.cos`
// with the JVM's own implementation. Reads raw big-endian doubles from stdin and writes, for
// each, the raw bits of `Math.sin(x)` and `Math.cos(x)`; flushes once no more input waits.
// Exits at the end of the input.
//
// `SoulshaleTrig.class` next to it is this file compiled with `javac --release 8 -g:none`.

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;

public final class SoulshaleTrig {
    public static void main(String[] args) throws IOException {
        DataInputStream in = new DataInputStream(new BufferedInputStream(System.in));
        DataOutputStream out = new DataOutputStream(new BufferedOutputStream(System.out));
        for (;;) {
            double x;
            try {
                x = in.readDouble();
            } catch (EOFException e) {
                return;
            }
            out.writeDouble(Math.sin(x));
            out.writeDouble(Math.cos(x));
            if (in.available() == 0) {
                out.flush();
            }
        }
    }
}
