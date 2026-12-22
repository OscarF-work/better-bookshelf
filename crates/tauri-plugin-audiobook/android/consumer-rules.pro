# The Rust side finds the plugin class by name and calls its constructor over
# JNI. Everything else is either referenced from the manifest (the service) or
# from code, and Media3 ships its own rules.
-keep class app.library.audiobook.AudiobookPlugin {
  public <init>(android.app.Activity);
}
