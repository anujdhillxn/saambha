import java.security.cert.CertificateFactory

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

val desktopCa = providers.environmentVariable("SAAMBHA_CA_FILE")
    .orElse(rootDir.resolve("../desktop/ca.pem").path)
val caResources = layout.buildDirectory.dir("generated/desktopCa/res")
val bundleDesktopCa by tasks.registering {
    val pem = file(desktopCa.get())
    val resource = caResources.map { it.file("raw/saambha_ca.der") }
    inputs.file(pem)
    outputs.file(resource)
    doLast {
        // Re-encode just the public certificate, never copy other PEM contents.
        val certificate = pem.inputStream().use {
            CertificateFactory.getInstance("X.509").generateCertificate(it)
        }
        resource.get().asFile.apply {
            parentFile.mkdirs()
            writeBytes(certificate.encoded)
        }
    }
}

android {
    sourceSets["main"].res.srcDir(caResources)
    namespace = "com.saambha.core"
    compileSdk = 34

    defaultConfig {
        minSdk = 26
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

tasks.named("preBuild") { dependsOn(bundleDesktopCa) }

dependencies {
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    api("com.pcremote:core:local")
    testImplementation("com.squareup.okhttp3:mockwebserver:4.12.0")
    testImplementation("com.squareup.okhttp3:okhttp-tls:4.12.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
