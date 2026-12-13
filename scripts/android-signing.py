#!/usr/bin/env python3
"""Add a release signing config to the generated Android project.

Run after `tauri android init`. Reads signing details from
src-tauri/gen/android/keystore.properties (written by CI), with keys:
storeFile, password, keyAlias.
"""
import pathlib
import sys

gradle = pathlib.Path("src-tauri/gen/android/app/build.gradle.kts")
src = gradle.read_text()
if "signingConfigs" in src:
    print("signing config already present")
    sys.exit(0)

signing = '''    signingConfigs {
        create("release") {
            val keystorePropertiesFile = rootProject.file("keystore.properties")
            val keystoreProperties = Properties()
            if (keystorePropertiesFile.exists()) {
                keystorePropertiesFile.inputStream().use { keystoreProperties.load(it) }
                keyAlias = keystoreProperties["keyAlias"] as String
                keyPassword = keystoreProperties["password"] as String
                storeFile = file(keystoreProperties["storeFile"] as String)
                storePassword = keystoreProperties["password"] as String
            }
        }
    }
    buildTypes {'''
src = src.replace("    buildTypes {", signing, 1)
src = src.replace(
    'getByName("release") {',
    'getByName("release") {\n            signingConfig = signingConfigs.getByName("release")',
    1,
)
if "import java.util.Properties" not in src:
    src = "import java.util.Properties\n" + src
gradle.write_text(src)
print("added release signing config")
