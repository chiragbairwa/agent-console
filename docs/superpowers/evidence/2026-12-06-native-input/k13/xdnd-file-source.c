/* Offer one text/uri-list entry to an XDND-aware window on the lab display.
 * Usage: xdnd-file-source :DISPLAY WINDOW X Y file:///percent-encoded/path
 * X and Y are relative to WINDOW.
 */
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void send_message(Display *display, Window target, Atom message,
                         long source, long flags, long a, long b, long c) {
    XEvent event = {0};
    event.xclient.type = ClientMessage;
    event.xclient.window = target;
    event.xclient.message_type = message;
    event.xclient.format = 32;
    event.xclient.data.l[0] = source;
    event.xclient.data.l[1] = flags;
    event.xclient.data.l[2] = a;
    event.xclient.data.l[3] = b;
    event.xclient.data.l[4] = c;
    XSendEvent(display, target, False, NoEventMask, &event);
    XFlush(display);
}

int main(int argc, char **argv) {
    if (argc != 6 || argv[1][0] != ':' || strncmp(argv[5], "file:///", 8)) {
        fprintf(stderr, "usage: %s :DISPLAY WINDOW X Y file:///path\n", argv[0]);
        return 2;
    }
    alarm(10);
    setvbuf(stdout, NULL, _IOLBF, 0);
    Display *display = XOpenDisplay(argv[1]);
    if (!display) {
        fprintf(stderr, "Could not open lab display %s\n", argv[1]);
        return 1;
    }

    Window root = DefaultRootWindow(display);
    Window target = strtoul(argv[2], NULL, 0);
    Window source = XCreateSimpleWindow(display, root, 0, 0, 1, 1, 0, 0, 0);
    Atom uri_type = XInternAtom(display, "text/uri-list", False);
    Atom selection = XInternAtom(display, "XdndSelection", False);
    Atom enter = XInternAtom(display, "XdndEnter", False);
    Atom position = XInternAtom(display, "XdndPosition", False);
    Atom status = XInternAtom(display, "XdndStatus", False);
    Atom drop = XInternAtom(display, "XdndDrop", False);
    Atom finished = XInternAtom(display, "XdndFinished", False);
    Atom copy = XInternAtom(display, "XdndActionCopy", False);

    XSetSelectionOwner(display, selection, source, CurrentTime);
    if (XGetSelectionOwner(display, selection) != source) {
        fprintf(stderr, "Failed to own XdndSelection\n");
        return 1;
    }
    int x = atoi(argv[3]), y = atoi(argv[4]);
    int root_x, root_y;
    Window child;
    if (!XTranslateCoordinates(display, target, root, x, y, &root_x, &root_y, &child)) {
        fprintf(stderr, "Failed to find target coordinates\n");
        return 1;
    }
    long point = ((long)root_x << 16) | (root_y & 0xffff);
    XWarpPointer(display, None, target, 0, 0, 0, 0, x, y);
    printf("source=0x%lx target=0x%lx root_point=%d,%d\n", source, target, root_x, root_y);
    send_message(display, target, enter, source, 5L << 24, uri_type, 0, 0);
    puts("sent XdndEnter (version 5, text/uri-list)");
    send_message(display, target, position, source, 0, point, CurrentTime, copy);
    puts("sent XdndPosition (copy)");

    int supplied = 0, accepted = 0, dropped = 0;
    while (1) {
        if (!XPending(display)) {
            struct pollfd connection = {ConnectionNumber(display), POLLIN, 0};
            if (poll(&connection, 1, 5000) <= 0) {
                fprintf(stderr, "Timed out waiting for XDND (supplied=%d accepted=%d dropped=%d)\n",
                        supplied, accepted, dropped);
                return 1;
            }
        }
        XEvent event;
        XNextEvent(display, &event);
        if (event.type == SelectionRequest) {
            XSelectionRequestEvent request = event.xselectionrequest;
            XEvent reply = {0};
            reply.xselection.type = SelectionNotify;
            reply.xselection.requestor = request.requestor;
            reply.xselection.selection = request.selection;
            reply.xselection.target = request.target;
            reply.xselection.time = request.time;
            if (request.requestor == target && request.selection == selection &&
                request.target == uri_type && request.property != None) {
                char *body = malloc(strlen(argv[5]) + 3);
                if (!body) return 1;
                int length = sprintf(body, "%s\r\n", argv[5]);
                XChangeProperty(display, target, request.property, uri_type, 8,
                                PropModeReplace, (unsigned char *)body, length);
                reply.xselection.property = request.property;
                free(body);
                supplied = 1;
                printf("served SelectionRequest: %s\n", argv[5]);
            }
            XSendEvent(display, request.requestor, False, NoEventMask, &reply);
            XFlush(display);
        } else if (event.type == ClientMessage &&
                   event.xclient.data.l[0] == (long)target) {
            if (event.xclient.message_type == status) {
                accepted = (event.xclient.data.l[1] & 1) != 0;
                printf("received XdndStatus accepted=%d\n", accepted);
            } else if (event.xclient.message_type == finished && dropped) {
                int success = (event.xclient.data.l[1] & 1) != 0;
                printf("received XdndFinished success=%d\n", success);
                XCloseDisplay(display);
                return !success;
            }
        }
        if (supplied && accepted && !dropped) {
            send_message(display, target, drop, source, 0, CurrentTime, 0, 0);
            dropped = 1;
            puts("sent XdndDrop");
        }
    }
}
