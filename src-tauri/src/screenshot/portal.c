// The GTK main loop is provided by Tauri. Subscribe before starting the portal
// so that even a synchronous denial or cancellation completes the session.
#include <gtk/gtk.h>
#define DESKTOP "org.freedesktop.portal.Desktop"
#define REQUEST "org.freedesktop.portal.Request"
static GDBusConnection *bus;
static gchar *path;
static guint subscription;
static guint generation;

static void release_request(void) {
    ++generation;
    if (subscription) g_dbus_connection_signal_unsubscribe(bus, subscription);
    subscription = 0;
    g_clear_object(&bus);
    g_clear_pointer(&path, g_free);
}

void mux_shot_cancel_portal(void) {
    if (path)
        g_dbus_connection_call(bus, DESKTOP, path, REQUEST, "Close", NULL, NULL,
            G_DBUS_CALL_FLAGS_NONE, -1, NULL, NULL, NULL);
    release_request();
}

static void report(const char *message) {
    GtkWidget *dialog = gtk_message_dialog_new(NULL, 0, GTK_MESSAGE_ERROR,
        GTK_BUTTONS_CLOSE, "%s", message);
    g_signal_connect_swapped(dialog, "response", G_CALLBACK(gtk_widget_destroy), dialog);
    gtk_widget_show(dialog);
}

static void response(GDBusConnection *connection, const char *sender, const char *object,
                     const char *interface, const char *signal, GVariant *args, gpointer data) {
    if (GPOINTER_TO_UINT(data) != generation) return;
    guint32 code;
    g_autoptr(GVariant) results = NULL;
    g_variant_get(args, "(u@a{sv})", &code, &results);
    release_request();
    if (code == 1) return;
    const char *uri;
    if (code || !g_variant_lookup(results, "uri", "&s", &uri)) {
        report("Screenshot not available from the desktop portal");
        return;
    }
    g_autoptr(GError) error = NULL;
    g_autofree char *filename = g_filename_from_uri(uri, NULL, &error);
    g_autoptr(GdkPixbuf) pixels = filename ? gdk_pixbuf_new_from_file(filename, &error) : NULL;
    if (!pixels) { report(error ? error->message : "Cannot read screenshot"); return; }
    gtk_clipboard_set_image(gtk_clipboard_get(GDK_SELECTION_CLIPBOARD), pixels);
}

static void requested(GObject *source, GAsyncResult *res, gpointer data) {
    g_autoptr(GError) error = NULL;
    g_autoptr(GVariant) reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source), res, &error);
    if (GPOINTER_TO_UINT(data) != generation) return;
    if (!reply) { release_request(); report(error->message); return; }
    const char *handle;
    g_variant_get(reply, "(&o)", &handle);
    if (!g_str_equal(path, handle)) {
        g_dbus_connection_signal_unsubscribe(bus, subscription);
        g_free(path);
        path = g_strdup(handle);
        subscription = g_dbus_connection_signal_subscribe(bus, DESKTOP, REQUEST, "Response",
            path, NULL, G_DBUS_SIGNAL_FLAGS_NONE, response, data, NULL);
    }
}

void mux_shot_portal(void) {
    if (bus) return;
    g_autoptr(GError) error = NULL;
    bus = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, &error);
    if (!bus) { report(error->message); return; }
    g_autofree char *sender = g_strdup(g_dbus_connection_get_unique_name(bus) + 1);
    g_strdelimit(sender, ".", '_');
    g_autofree char *token = g_strdup_printf("muxlayer_%u", g_random_int());
    path = g_strdup_printf("/org/freedesktop/portal/desktop/request/%s/%s", sender, token);
    gpointer id = GUINT_TO_POINTER(++generation);
    subscription = g_dbus_connection_signal_subscribe(bus, DESKTOP, REQUEST, "Response",
        path, NULL, G_DBUS_SIGNAL_FLAGS_NONE, response, id, NULL);
    GVariantBuilder options;
    g_variant_builder_init(&options, G_VARIANT_TYPE_VARDICT);
    g_variant_builder_add(&options, "{sv}", "handle_token", g_variant_new_string(token));
    g_variant_builder_add(&options, "{sv}", "interactive", g_variant_new_boolean(TRUE));
    g_dbus_connection_call(bus, DESKTOP, "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot", "Screenshot", g_variant_new("(sa{sv})", "", &options),
        G_VARIANT_TYPE("(o)"), G_DBUS_CALL_FLAGS_NONE, -1, NULL, requested, id);
}
