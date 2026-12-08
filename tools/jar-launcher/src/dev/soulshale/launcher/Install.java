// Copyright Hannes Thöne. Licensed under the Apache License, Version 2.0.
package dev.soulshale.launcher;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.DirectoryStream;
import java.nio.file.FileVisitResult;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.SimpleFileVisitor;
import java.nio.file.StandardCopyOption;
import java.nio.file.attribute.BasicFileAttributes;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.List;

/**
 * Unpacks the programs of a platform into {@code <bin>/<release>/}, once: each is checked against
 * its SHA-256 while it is written, made executable, and the folder only takes its name when all
 * are in place. A folder that is complete is used as it is, so an update Soulshale installs there
 * itself ({@code updates.auto-update}) stays until another release of the jar starts. Folders of
 * other releases are removed.
 */
final class Install {
    private Install() {}

    /** The program to start, unpacked if it is not yet. */
    static Path ensure(Contents contents, String platform, Path bin) throws LaunchException {
        List<Contents.Program> programs = contents.programs(platform);
        Path target = bin.resolve(contents.release());
        Path program = target.resolve(Platform.windows() ? "soulshale.exe" : "soulshale");
        if (complete(target, programs)) {
            return program;
        }
        System.out.println(Launcher.PREFIX + "Unpacking Soulshale " + contents.release() + " ("
                + platform + ") into " + target);
        Path part = bin.resolve(contents.release() + ".part");
        try {
            removeTree(part);
            Files.createDirectories(part);
            for (Contents.Program p : programs) {
                unpack(platform, p, part.resolve(p.file));
            }
            removeTree(target);
            Files.move(part, target, StandardCopyOption.ATOMIC_MOVE);
            removeOthers(bin, target);
        } catch (IOException e) {
            throw new LaunchException("Cannot unpack Soulshale into " + target + ": " + e
                    + ". The server folder must be writable.");
        }
        return program;
    }

    private static boolean complete(Path dir, List<Contents.Program> programs) {
        for (Contents.Program p : programs) {
            if (!Files.isRegularFile(dir.resolve(p.file))) {
                return false;
            }
        }
        return true;
    }

    private static void unpack(String platform, Contents.Program program, Path to)
            throws IOException, LaunchException {
        MessageDigest digest = sha256();
        byte[] buffer = new byte[1 << 16];
        try (InputStream in = Contents.open(platform + "/" + program.file);
                OutputStream out = Files.newOutputStream(to)) {
            int n;
            while ((n = in.read(buffer)) != -1) {
                digest.update(buffer, 0, n);
                out.write(buffer, 0, n);
            }
        }
        String actual = hex(digest.digest());
        if (!actual.equals(program.sha256)) {
            throw Contents.damaged(platform + "/" + program.file + " has the SHA-256 " + actual
                    + ", expected " + program.sha256);
        }
        if (!to.toFile().setExecutable(true, false)) {
            throw new IOException("cannot make " + to + " executable");
        }
    }

    /** Removes the folders of other releases (and unfinished ones) below {@code bin}. */
    private static void removeOthers(Path bin, Path keep) throws IOException {
        try (DirectoryStream<Path> entries = Files.newDirectoryStream(bin)) {
            for (Path entry : entries) {
                if (!entry.equals(keep)) {
                    removeTree(entry);
                }
            }
        }
    }

    private static void removeTree(Path path) throws IOException {
        if (!Files.exists(path)) {
            return;
        }
        Files.walkFileTree(path, new SimpleFileVisitor<Path>() {
            @Override
            public FileVisitResult visitFile(Path file, BasicFileAttributes attrs) throws IOException {
                Files.delete(file);
                return FileVisitResult.CONTINUE;
            }

            @Override
            public FileVisitResult postVisitDirectory(Path dir, IOException e) throws IOException {
                if (e != null) {
                    throw e;
                }
                Files.delete(dir);
                return FileVisitResult.CONTINUE;
            }
        });
    }

    private static MessageDigest sha256() {
        try {
            return MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException e) {
            // Every Java platform has SHA-256.
            throw new IllegalStateException(e);
        }
    }

    private static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder(bytes.length * 2);
        for (byte b : bytes) {
            text.append(String.format("%02x", b & 0xff));
        }
        return text.toString();
    }
}
