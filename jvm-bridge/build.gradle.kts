import org.jetbrains.kotlin.gradle.dsl.JvmDefaultMode
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    kotlin("jvm") version "2.4.10"
    application
}

repositories {
    mavenCentral()
    maven("https://jitpack.io")
}

dependencies {
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json-okio:1.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-protobuf:1.11.0")

    implementation("com.squareup.okhttp3:okhttp:5.4.0")
    implementation("com.squareup.okhttp3:okhttp-brotli:5.4.0")
    implementation("com.squareup.okhttp3:okhttp-zstd:5.4.0")
    implementation("org.jsoup:jsoup:1.22.2")
    implementation("org.json:json:20250517")
    implementation("com.github.mihonapp:injekt:91edab2317")
    implementation("io.github.dokar3:quickjs-kt-jvm:1.0.0-alpha13")
    implementation("com.twelvemonkeys.imageio:imageio-webp:3.12.0")
    implementation("org.bouncycastle:bcprov-jdk18on:1.80")

    testImplementation("org.junit.jupiter:junit-jupiter:5.11.4")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
        jvmDefault.set(JvmDefaultMode.ENABLE)
    }
}

application {
    mainClass.set("io.kuroha.bridge.MainKt")
    applicationDefaultJvmArgs = listOf(
        "-Djava.awt.headless=true",
        "-Xms8m",
        "-Xmx64m",
        "-XX:+UseSerialGC",
        "-XX:MaxHeapFreeRatio=20",
        "-XX:MinHeapFreeRatio=10",
        "-XX:-ShrinkHeapInSteps",
        "-XX:TieredStopAtLevel=1",
        "-Xss256k",
        "-XX:ReservedCodeCacheSize=24m",
        "-XX:MaxMetaspaceSize=96m",
    )
}

tasks.test {
    useJUnitPlatform()
    jvmArgs("-Djava.awt.headless=true")
}
