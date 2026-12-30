/*
 * psvr2-triggers-gui — Native GTK3 + WebKit2GTK desktop wrapper for PSVR2 Sense
 * Adaptive Triggers API & Control Panel.
 *
 * Automatically starts the bundled `psvr2-triggersd` daemon if 127.0.0.1:8765 is
 * not already listening, displays the embedded dark control panel in a native
 * window, and cleanly stops the child daemon on exit.
 */

#include <arpa/inet.h>
#include <errno.h>
#include <libgen.h>
#include <limits.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#include <gtk/gtk.h>
#include <webkit2/webkit2.h>

#define API_HOST "127.0.0.1"
#define API_PORT 8765
#define API_URL  "http://127.0.0.1:8765/"

static pid_t g_daemon_pid = -1;

static bool is_port_open(const char *host, int port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return false;

    struct timeval tv = { .tv_sec = 0, .tv_usec = 100000 };
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    inet_pton(AF_INET, host, &addr.sin_addr);

    int ok = connect(fd, (struct sockaddr *)&addr, sizeof(addr));
    close(fd);
    return ok == 0;
}

static void find_daemon_path(char *out, size_t out_sz) {
    char self_path[PATH_MAX];
    ssize_t len = readlink("/proc/self/exe", self_path, sizeof(self_path) - 1);
    if (len > 0) {
        self_path[len] = '\0';
        char *dir = dirname(self_path);
        snprintf(out, out_sz, "%s/psvr2-triggersd", dir);
        if (access(out, X_OK) == 0) {
            return;
        }
    }
    snprintf(out, out_sz, "psvr2-triggersd");
}

static void ensure_daemon_running(void) {
    if (is_port_open(API_HOST, API_PORT)) {
        return;
    }

    char daemon_bin[PATH_MAX];
    find_daemon_path(daemon_bin, sizeof(daemon_bin));

    pid_t pid = fork();
    if (pid == 0) {
        execlp(daemon_bin, daemon_bin, (char *)NULL);
        perror("Failed to launch psvr2-triggersd");
        _exit(127);
    } else if (pid > 0) {
        g_daemon_pid = pid;
        for (int i = 0; i < 60; i++) {
            if (is_port_open(API_HOST, API_PORT)) {
                break;
            }
            usleep(50000);
        }
    }
}

static void stop_child_daemon(void) {
    if (g_daemon_pid > 0) {
        kill(g_daemon_pid, SIGTERM);
        int status = 0;
        waitpid(g_daemon_pid, &status, 0);
        g_daemon_pid = -1;
    }
}

static void on_window_destroy(GtkWidget *widget, gpointer data) {
    (void)widget;
    (void)data;
    gtk_main_quit();
}

int main(int argc, char *argv[]) {
    gtk_init(&argc, &argv);
    ensure_daemon_running();

    GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window), "PSVR2 Sense Adaptive Triggers");
    gtk_window_set_default_size(GTK_WINDOW(window), 1280, 860);
    gtk_window_set_position(GTK_WINDOW(window), GTK_WIN_POS_CENTER);

    /* Match the dark UI background so there is zero white flash on startup */
    GdkRGBA bg = { .red = 0.043, .green = 0.059, .blue = 0.090, .alpha = 1.0 };
    WebKitWebView *webview = WEBKIT_WEB_VIEW(webkit_web_view_new());
    webkit_web_view_set_background_color(webview, &bg);

    WebKitSettings *settings = webkit_web_view_get_settings(webview);
    webkit_settings_set_enable_developer_extras(settings, FALSE);
    webkit_settings_set_enable_smooth_scrolling(settings, TRUE);

    gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(webview));
    g_signal_connect(window, "destroy", G_CALLBACK(on_window_destroy), NULL);

    webkit_web_view_load_uri(webview, API_URL);
    gtk_widget_show_all(window);

    gtk_main();
    stop_child_daemon();
    return 0;
}
