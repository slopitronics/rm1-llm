/*
	OSGLURM1.c: Mini vMac platform glue for rm1-llm (plan C12, specs/mac.md "Local Mac").

	Copyright (C) 2026 the rm1-llm authors. Based on Mini vMac's OSGLUNDS.c and OSGLUXWN.c,
	Copyright (C) Paul C. Pratt and others.

	You can redistribute this file and/or modify it under the terms of version 2 of the GNU
	General Public License as published by the Free Software Foundation. You should have
	received a copy of the license along with this file; see the file COPYING.

	This file is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY;
	without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR
	PURPOSE. See the license for more details.
*/

/*
	A windowless Mac Plus, driven through pipes by the rm1-llm app, which runs it as a child
	process (so its GPL code is never linked into the app, and a crash can't take the app
	down). The pipes speak the same protocol as tools/mac/mac.py over HTTP:

	stdout: frames. One line of JSON {"seq", "state", "msg", "w", "h", "x", "y", "rw", "rh"},
		a newline, then the rw x rh rectangle at (x, y) of the w x h screen, row by row, rows
		padded to whole bytes, most significant bit first, 1 = black (the Mac's own format).
		At most one frame every FRAME_MS ms, changes merged.
	stdin: input, one line at a time, comma-separated: m:X:Y (pointer to Mac pixel X, Y,
		absolute), d / u (button down / up), k:NAME:1 / k:NAME:0 (a DOM key name such as
		ArrowLeft, KeyQ, Shift, Meta), t:NAME:0 / t:NAME:1 (type that key, 1 = with Shift:
		typed keys go one after another, quickly, MAC-19), f (send the whole screen next:
		the app thawed us, MAC-20). End of input (the app went away) turns the Mac off.
	stderr: diagnostics.

	Usage: rm1-minivmac [--dir DIR] [--speed N] [--min-hold-ticks N] [--disks-url URL]
		DIR holds vMac.ROM (a Mac Plus ROM) and the disks disk1.dsk, disk2.dsk, ... (the first
		one missing ends the list). N for --speed: 0 = 1x (default), 1 = 2x, ..., 6 = all out.
		URL (http://HOST:PORT) is tools/macdisk/macdisk.py: its disks are inserted after the
		local ones, locked, and read over HTTP as the Mac asks (MAC-16).

	MAC-11: a key press reaches the Mac held for at least --min-hold-ticks ticks (default 7,
	~116 ms): games read the keyboard once a tick of theirs and missed quick taps. The next
	event for the same key waits GAP_TICKS after a release, so a double tap stays two presses.
*/

#include "CNFGRAPI.h"
#include <ctype.h>
#include <errno.h>
#include <poll.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>
#include "SYSDEPNS.h"
#include "ENDIANAC.h"

#include "MYOSGLUE.h"

#include "STRCONST.h"

/* --- some simple utilities --- */

GLOBALOSGLUPROC MyMoveBytes(anyp srcPtr, anyp destPtr, si5b byteCount)
{
	(void) memcpy((char *)destPtr, (char *)srcPtr, byteCount);
}

/* --- control mode and internationalization --- */

#define NeedCell2PlainAsciiMap 1

#include "INTLCHAR.h"

#define WriteExtraErr(s)

/* --- information about the environment --- */

#define WantColorTransValid 0

#include "COMOSGLU.h"

#include "PBUFSTDC.h"

#include "CONTROLM.h"

LOCALPROC NativeStrFromCStr(char *r, char *s)
{
	ui3b ps[ClStrMaxLength];
	int i;
	int L;

	ClStrFromSubstCStr(&L, ps, s);

	for (i = 0; i < L; ++i) {
		r[i] = Cell2PlainAsciiMap[ps[i]];
	}

	r[L] = 0;
}

/* Disk names are plain ASCII here: anything else becomes '?'. */
LOCALFUNC tMacErr NativeTextToMacRomanPbuf(char *x, tPbuf *r)
{
	ui5b L;
	ui3p p;
	ui5b i;

	if (NULL == x) {
		return mnvm_miscErr;
	}
	L = strlen(x);
	p = (ui3p)malloc(L);
	if (NULL == p) {
		return mnvm_miscErr;
	}
	for (i = 0; i < L; ++i) {
		ui3b v = (ui3b)x[i];
		p[i] = (v >= 128) ? '?' : ((10 == v) ? 13 : v);
	}
	return PbufNewFromPtr(p, L, r);
}

/* For a new disk's file name: plain ASCII, nothing that leaves the folder. */
LOCALFUNC blnr MacRomanTextToNativePtr(tPbuf i, blnr IsFileName, ui3p *r)
{
	ui3p src = (ui3p)PbufDat[i];
	ui5b L = PbufSize[i];
	ui3p p = (ui3p)malloc(L + 1);
	ui5b j;

	if (NULL == p) {
		return falseblnr;
	}
	for (j = 0; j < L; ++j) {
		ui3b x = src[j];
		if (x >= 128 || x < 32) {
			x = IsFileName ? '-' : '?';
		} else if (IsFileName && (x == '/' || x == '\\' || x == ':')) {
			x = '-';
		}
		p[j] = x;
	}
	if (IsFileName && L > 0 && '.' == p[0]) {
		p[0] = '-';
	}
	p[L] = 0;
	*r = p;
	return trueblnr;
}

/* Control mode's full-screen toggle: there is no window. */
LOCALPROC ToggleWantFullScreen(void)
{
}

/* --- the protocol: frames out --- */

#define FRAME_MS 33 /* at most 30 frames a second */

LOCALVAR ui5b FrameSeq = 0;
LOCALVAR ui5b TickCount = 0; /* emulated ticks run (for key timing) */
LOCALVAR ui5b LastFrameMs = 0;

LOCALFUNC ui5b NowMs(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (ui5b)(t.tv_sec * 1000 + t.tv_nsec / 1000000);
}

/* A frame with no pixels: the state and a message (e.g. why the Mac can't start). */
LOCALPROC SendState(char *state, char *msg)
{
	char clean[200];
	int i;

	for (i = 0; msg[i] != 0 && i < (int)sizeof(clean) - 1; ++i) {
		char c = msg[i];
		clean[i] = (c == '"' || c == '\\' || (unsigned char)c < 32) ? ' ' : c;
	}
	clean[i] = 0;
	++FrameSeq;
	printf("{\"seq\": %u, \"state\": \"%s\", \"msg\": \"%s\", \"w\": %d, \"h\": %d, "
		"\"x\": 0, \"y\": 0, \"rw\": 0, \"rh\": 0}\n",
		(unsigned)FrameSeq, state, clean, vMacScreenWidth, vMacScreenHeight);
	fflush(stdout);
}

/* The changed rectangle, whole bytes wide, from what the Mac (or a message) shows now. */
LOCALPROC SendChanges(void)
{
	int top = ScreenChangedTop;
	int bottom = ScreenChangedBottom;
	int left = ScreenChangedLeft & ~7;
	int right = (ScreenChangedRight + 7) & ~7;
	int rowBytes = vMacScreenWidth / 8;
	ui3p buf = GetCurDrawBuff();
	int y;

	if (right > vMacScreenWidth) {
		right = vMacScreenWidth;
	}
	++FrameSeq;
	printf("{\"seq\": %u, \"state\": \"running\", \"msg\": \"\", \"w\": %d, \"h\": %d, "
		"\"x\": %d, \"y\": %d, \"rw\": %d, \"rh\": %d}\n",
		(unsigned)FrameSeq, vMacScreenWidth, vMacScreenHeight,
		left, top, right - left, bottom - top);
	for (y = top; y < bottom; ++y) {
		(void) fwrite(buf + y * rowBytes + left / 8, 1, (right - left) / 8, stdout);
	}
	fflush(stdout);
}

LOCALPROC MyDrawChangesAndClear(void)
{
	ui5b now;

	if (ScreenChangedBottom > ScreenChangedTop
		&& (now = NowMs()) - LastFrameMs >= FRAME_MS)
	{
		SendChanges();
		ScreenClearChanges();
		LastFrameMs = now;
	}
}

GLOBALOSGLUPROC DoneWithDrawingForTick(void)
{
	MyDrawChangesAndClear();
}

/* --- the protocol: input in --- */

LOCALVAR int MinHoldTicks = 7;
#define GAP_TICKS 2

/* DOM key and code names → Mac key codes. */
typedef struct { const char *name; ui3r mkc; } KeyName;
LOCALVAR const KeyName KeyNames[] = {
	{"ArrowLeft", MKC_Left}, {"ArrowRight", MKC_Right},
	{"ArrowUp", MKC_Up}, {"ArrowDown", MKC_Down},
	{"Shift", MKC_Shift}, {"Meta", MKC_Command}, {"Alt", MKC_Option},
	{"Control", MKC_Control}, {"CapsLock", MKC_CapsLock},
	{"Space", MKC_Space}, {"Enter", MKC_Return}, {"Escape", MKC_Escape},
	{"Tab", MKC_Tab}, {"Backspace", MKC_BackSpace},
	{"Minus", MKC_Minus}, {"Equal", MKC_Equal}, {"Semicolon", MKC_SemiColon},
	{"Quote", MKC_SingleQuote}, {"Comma", MKC_Comma}, {"Period", MKC_Period},
	{"Slash", MKC_Slash}, {"Backslash", MKC_BackSlash}, {"Backquote", MKC_Grave},
	{"BracketLeft", MKC_LeftBracket}, {"BracketRight", MKC_RightBracket},
	{"KeyA", MKC_A}, {"KeyB", MKC_B}, {"KeyC", MKC_C}, {"KeyD", MKC_D},
	{"KeyE", MKC_E}, {"KeyF", MKC_F}, {"KeyG", MKC_G}, {"KeyH", MKC_H},
	{"KeyI", MKC_I}, {"KeyJ", MKC_J}, {"KeyK", MKC_K}, {"KeyL", MKC_L},
	{"KeyM", MKC_M}, {"KeyN", MKC_N}, {"KeyO", MKC_O}, {"KeyP", MKC_P},
	{"KeyQ", MKC_Q}, {"KeyR", MKC_R}, {"KeyS", MKC_S}, {"KeyT", MKC_T},
	{"KeyU", MKC_U}, {"KeyV", MKC_V}, {"KeyW", MKC_W}, {"KeyX", MKC_X},
	{"KeyY", MKC_Y}, {"KeyZ", MKC_Z},
	{"Digit0", MKC_0}, {"Digit1", MKC_1}, {"Digit2", MKC_2}, {"Digit3", MKC_3},
	{"Digit4", MKC_4}, {"Digit5", MKC_5}, {"Digit6", MKC_6}, {"Digit7", MKC_7},
	{"Digit8", MKC_8}, {"Digit9", MKC_9},
	{NULL, 0}
};

LOCALFUNC int MacKeyCode(const char *name)
{
	const KeyName *k;

	for (k = KeyNames; k->name != NULL; ++k) {
		if (0 == strcmp(k->name, name)) {
			return k->mkc;
		}
	}
	return -1;
}

/* MAC-11: key events wait here until their tick. */
#define KEYQ_SIZE 64
typedef struct { ui5b due; ui3r mkc; blnr down; } KeyEvt;
LOCALVAR KeyEvt KeyQ[KEYQ_SIZE];
LOCALVAR int KeyQLen = 0;
LOCALVAR ui5b KeyReady[128]; /* the tick each key's next event may come, at the earliest */
LOCALVAR blnr KeyDown[128];

LOCALPROC KeyAdd(ui3r mkc, blnr down)
{
	ui5b due = TickCount;
	int i;

	if (KeyQLen >= KEYQ_SIZE || mkc >= 128) {
		return;
	}
	if ((si5b)(KeyReady[mkc] - due) > 0) {
		due = KeyReady[mkc];
	}
	KeyReady[mkc] = due + (down ? MinHoldTicks : GAP_TICKS);
	/* Keep the queue in time order (stable: same tick, arrival order). */
	i = KeyQLen++;
	while (i > 0 && (si5b)(KeyQ[i - 1].due - due) > 0) {
		KeyQ[i] = KeyQ[i - 1];
		--i;
	}
	KeyQ[i].due = due;
	KeyQ[i].mkc = mkc;
	KeyQ[i].down = down;
}

LOCALPROC KeyDoDue(void)
{
	int n = 0;
	int i;

	while (n < KeyQLen && (si5b)(KeyQ[n].due - TickCount) <= 0) {
		KeyEvt *e = &KeyQ[n++];
		if (e->down || KeyDown[e->mkc]) {
			Keyboard_UpdateKeyMap(e->mkc, e->down);
			KeyDown[e->mkc] = e->down;
		}
	}
	for (i = n; i < KeyQLen; ++i) {
		KeyQ[i - n] = KeyQ[i];
	}
	KeyQLen -= n;
}

/* MAC-19: typed keys (handwriting read by the model), one after another: Shift (if wanted) and
   the key down for TYPE_HOLD_TICKS, then up, TYPE_GAP_TICKS before the next. */
#define TYPEQ_SIZE 2048
#define TYPE_HOLD_TICKS 2
#define TYPE_GAP_TICKS 1
typedef struct { ui3r mkc; blnr shift; } TypedKey;
LOCALVAR TypedKey TypeQ[TYPEQ_SIZE];
LOCALVAR int TypeHead = 0;
LOCALVAR int TypeLen = 0;
LOCALVAR blnr TypeIsDown = falseblnr;
LOCALVAR ui5b TypeAt = 0;

LOCALPROC TypeAdd(ui3r mkc, blnr shift)
{
	if (TypeLen < TYPEQ_SIZE) {
		TypedKey *t = &TypeQ[(TypeHead + TypeLen++) % TYPEQ_SIZE];
		t->mkc = mkc;
		t->shift = shift;
	}
}

LOCALPROC TypeDoDue(void)
{
	TypedKey *t;

	if (TypeLen == 0 || (si5b)(TypeAt - TickCount) > 0) {
		return;
	}
	t = &TypeQ[TypeHead];
	if (! TypeIsDown) {
		if (t->shift) {
			Keyboard_UpdateKeyMap(MKC_Shift, trueblnr);
		}
		Keyboard_UpdateKeyMap(t->mkc, trueblnr);
		TypeIsDown = trueblnr;
		TypeAt = TickCount + TYPE_HOLD_TICKS;
	} else {
		Keyboard_UpdateKeyMap(t->mkc, falseblnr);
		if (t->shift && ! KeyDown[MKC_Shift]) {
			Keyboard_UpdateKeyMap(MKC_Shift, falseblnr);
		}
		TypeIsDown = falseblnr;
		TypeAt = TickCount + TYPE_GAP_TICKS;
		TypeHead = (TypeHead + 1) % TYPEQ_SIZE;
		--TypeLen;
	}
}

LOCALPROC DoInputLine(char *line)
{
	char *tok;
	char *save = NULL;

	for (tok = strtok_r(line, ",", &save); tok != NULL;
		tok = strtok_r(NULL, ",", &save))
	{
		if (tok[0] == 'm' && tok[1] == ':') {
			int h;
			int v;
			if (2 == sscanf(tok + 2, "%d:%d", &h, &v)) {
				if (h < 0) h = 0;
				if (v < 0) v = 0;
				if (h >= vMacScreenWidth) h = vMacScreenWidth - 1;
				if (v >= vMacScreenHeight) v = vMacScreenHeight - 1;
				MyMousePositionSet(h, v);
			}
		} else if (0 == strcmp(tok, "d") || 0 == strcmp(tok, "u")) {
			MyMouseButtonSet(tok[0] == 'd');
		} else if (tok[0] == 'k' && tok[1] == ':') {
			char *name = tok + 2;
			char *colon = strrchr(name, ':');
			int mkc;
			if (colon != NULL) {
				*colon = 0;
				mkc = MacKeyCode(name);
				if (mkc >= 0) {
					KeyAdd((ui3r)mkc, colon[1] == '1');
				} else {
					fprintf(stderr, "rm1-minivmac: unknown key %s\n", name);
				}
			}
		} else if (tok[0] == 't' && tok[1] == ':') {
			char *name = tok + 2;
			char *colon = strrchr(name, ':');
			int mkc;
			if (colon != NULL) {
				*colon = 0;
				mkc = MacKeyCode(name);
				if (mkc >= 0) {
					TypeAdd((ui3r)mkc, colon[1] == '1');
				} else {
					fprintf(stderr, "rm1-minivmac: unknown key %s\n", name);
				}
			}
		} else if (0 == strcmp(tok, "f")) {
			NeedWholeScreenDraw = trueblnr;
		} else {
			fprintf(stderr, "rm1-minivmac: bad input %s\n", tok);
		}
	}
}

LOCALVAR char InBuf[4096];
LOCALVAR int InLen = 0;

/* Whatever input has arrived (stdin is non-blocking). End of input turns the Mac off. */
LOCALPROC ReadInput(void)
{
	for (;;) {
		ssize_t n = read(0, InBuf + InLen, sizeof(InBuf) - 1 - InLen);
		if (n > 0) {
			char *start = InBuf;
			char *nl;
			InLen += n;
			InBuf[InLen] = 0;
			while ((nl = strchr(start, '\n')) != NULL) {
				*nl = 0;
				DoInputLine(start);
				start = nl + 1;
			}
			InLen -= start - InBuf;
			memmove(InBuf, start, InLen);
			if (InLen >= (int)sizeof(InBuf) - 1) {
				InLen = 0; /* a line too long to be ours: drop it */
			}
		} else if (n == 0) {
			ForceMacOff = trueblnr;
			return;
		} else {
			if (errno != EAGAIN && errno != EINTR) {
				ForceMacOff = trueblnr;
			}
			return;
		}
	}
}

/* --- drives (as OSGLUNDS.c, paths relative to --dir) --- */

#define NotAfileRef NULL

LOCALVAR FILE *Drives[NumDrives];
LOCALVAR char *DriveNames[NumDrives];
/* MAC-16: a library disk (no file): its name on the server and its size. */
LOCALVAR char *RemoteNames[NumDrives];
LOCALVAR ui5r RemoteSizes[NumDrives];

LOCALPROC InitDrives(void)
{
	tDrive i;

	for (i = 0; i < NumDrives; ++i) {
		Drives[i] = NotAfileRef;
		DriveNames[i] = NULL;
		RemoteNames[i] = NULL;
	}
}

/* --- library disks over HTTP (MAC-16) --- */

LOCALVAR char *DiskHost = NULL;
LOCALVAR char DiskPort[8] = "80";
LOCALVAR int HttpFd = -1;
#define HTTP_TIMEOUT_S 5

LOCALFUNC blnr ParseDisksUrl(char *url)
{
	char *h;
	char *colon;
	char *slash;

	if (0 != strncmp(url, "http://", 7)) {
		return falseblnr;
	}
	h = strdup(url + 7);
	slash = strchr(h, '/');
	if (slash != NULL) {
		*slash = 0;
	}
	colon = strchr(h, ':');
	if (colon != NULL) {
		*colon = 0;
		(void) snprintf(DiskPort, sizeof(DiskPort), "%s", colon + 1);
	}
	DiskHost = h;
	return *h != 0;
}

LOCALPROC HttpClose(void)
{
	if (HttpFd >= 0) {
		close(HttpFd);
		HttpFd = -1;
	}
}

LOCALFUNC blnr HttpConnect(void)
{
	struct addrinfo hints;
	struct addrinfo *res;
	struct timeval tv;
	int one = 1;
	int fd;

	memset(&hints, 0, sizeof(hints));
	hints.ai_family = AF_UNSPEC;
	hints.ai_socktype = SOCK_STREAM;
	if (0 != getaddrinfo(DiskHost, DiskPort, &hints, &res)) {
		return falseblnr;
	}
	fd = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
	if (fd >= 0) {
		tv.tv_sec = HTTP_TIMEOUT_S;
		tv.tv_usec = 0;
		(void) setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
		(void) setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
		(void) setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
		if (0 != connect(fd, res->ai_addr, res->ai_addrlen)) {
			close(fd);
			fd = -1;
		}
	}
	freeaddrinfo(res);
	HttpFd = fd;
	return fd >= 0;
}

/* One GET on the kept-alive connection: the body, exactly *len bytes (at most max). */
LOCALFUNC blnr HttpGet1(const char *path, ui3p out, ui5r max, ui5r *len)
{
	char req[512];
	char head[4096];
	int have = 0;
	char *end = NULL;
	char *cl;
	long n;
	ui5r got;
	int status;

	if (HttpFd < 0 && ! HttpConnect()) {
		return falseblnr;
	}
	n = snprintf(req, sizeof(req), "GET %s HTTP/1.1\r\nHost: %s\r\n\r\n", path, DiskHost);
	if (n >= (long)sizeof(req) || send(HttpFd, req, n, MSG_NOSIGNAL) != n) {
		return falseblnr;
	}
	while (end == NULL) {
		ssize_t r = recv(HttpFd, head + have, sizeof(head) - 1 - have, 0);
		if (r <= 0) {
			return falseblnr;
		}
		have += r;
		head[have] = 0;
		end = strstr(head, "\r\n\r\n");
		if (end == NULL && have >= (int)sizeof(head) - 1) {
			return falseblnr;
		}
	}
	*end = 0;
	end += 4;
	if (1 != sscanf(head, "HTTP/1.%*d %d", &status) || status != 200) {
		return falseblnr; /* the connection is closed: its body is left unread */
	}
	for (cl = head; *cl != 0; ++cl) {
		*cl = tolower((unsigned char)*cl); /* header names are case-blind */
	}
	cl = strstr(head, "\r\ncontent-length:");
	if (cl == NULL) {
		return falseblnr;
	}
	n = strtol(cl + 17, NULL, 10);
	if (n < 0 || (ui5r)n > max) {
		return falseblnr;
	}
	got = have - (end - head);
	if (got > (ui5r)n) {
		return falseblnr;
	}
	memcpy(out, end, got);
	while (got < (ui5r)n) {
		ssize_t r = recv(HttpFd, out + got, n - got, 0);
		if (r <= 0) {
			return falseblnr;
		}
		got += r;
	}
	*len = n;
	return trueblnr;
}

/* A GET, on a fresh connection if the kept one fails (the server may have closed it). */
LOCALFUNC blnr HttpGet(const char *path, ui3p out, ui5r max, ui5r *len)
{
	int tries;

	for (tries = 0; tries < 2; ++tries) {
		if (HttpGet1(path, out, max, len)) {
			return trueblnr;
		}
		HttpClose();
	}
	fprintf(stderr, "rm1-minivmac: library disks: GET %s failed\n", path);
	return falseblnr;
}

LOCALPROC UrlEncode(char *out, size_t max, const char *s)
{
	size_t o = 0;

	for (; *s != 0 && o + 4 < max; ++s) {
		unsigned char c = (unsigned char)*s;
		if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9')
			|| c == '.' || c == '-' || c == '_')
		{
			out[o++] = c;
		} else {
			o += snprintf(out + o, max - o, "%%%02X", c);
		}
	}
	out[o] = 0;
}

/* Reads go through a cache of CHUNK-sized pieces: the Mac reads a few KB at a time. */
#define CHUNK 0x10000
#define NCHUNKS 64 /* 4 MB */
typedef struct { int drive; ui5r index; ui5r len; ui5r used; ui3p data; } Chunk;
LOCALVAR Chunk Chunks[NCHUNKS];
LOCALVAR ui5r ChunkClock = 0;

LOCALFUNC Chunk *GetChunk(tDrive d, ui5r index)
{
	Chunk *c;
	Chunk *victim = &Chunks[0];
	char name[300];
	char path[400];
	ui5r off = index * CHUNK;
	ui5r want;
	int i;

	for (i = 0; i < NCHUNKS; ++i) {
		c = &Chunks[i];
		if (c->data != NULL && c->drive == (int)d && c->index == index) {
			c->used = ++ChunkClock;
			return c;
		}
		if (c->data == NULL || c->used < victim->used) {
			victim = c;
		}
	}
	if (victim->data == NULL) {
		victim->data = (ui3p)malloc(CHUNK);
		if (victim->data == NULL) {
			return NULL;
		}
	}
	victim->drive = -1;
	want = RemoteSizes[d] - off;
	if (want > CHUNK) {
		want = CHUNK;
	}
	UrlEncode(name, sizeof(name), RemoteNames[d]);
	(void) snprintf(path, sizeof(path), "/read?d=%s&o=%lu&n=%lu", name,
		(unsigned long)off, (unsigned long)want);
	if (! HttpGet(path, victim->data, CHUNK, &victim->len) || victim->len != want) {
		return NULL;
	}
	victim->drive = d;
	victim->index = index;
	victim->used = ++ChunkClock;
	return victim;
}

LOCALFUNC tMacErr RemoteTransfer(blnr IsWrite, ui3p Buffer, tDrive d,
	ui5r Start, ui5r Count, ui5r *ActCount)
{
	ui5r done = 0;

	if (IsWrite) {
		return mnvm_wPrErr; /* library disks are read-only */
	}
	if (Start > RemoteSizes[d] || Count > RemoteSizes[d] - Start) {
		return mnvm_miscErr;
	}
	while (done < Count) {
		ui5r at = Start + done;
		ui5r in = at % CHUNK;
		ui5r n = Count - done;
		Chunk *c = GetChunk(d, at / CHUNK);
		if (c == NULL) {
			break;
		}
		if (n > c->len - in) {
			n = c->len - in;
		}
		memcpy(Buffer + done, c->data + in, n);
		done += n;
	}
	if (nullpr != ActCount) {
		*ActCount = done;
	}
	return (done == Count) ? mnvm_noErr : mnvm_miscErr;
}

LOCALPROC ForgetChunks(tDrive d)
{
	int i;

	for (i = 0; i < NCHUNKS; ++i) {
		if (Chunks[i].drive == (int)d) {
			Chunks[i].drive = -1;
			Chunks[i].used = 0;
		}
	}
}

/* Insert the server's disks after the local ones, locked. */
LOCALPROC LoadRemoteImages(void)
{
	static ui3b list[16384];
	ui5r len;
	char *line;
	char *save = NULL;
	tDrive d;

	if (DiskHost == NULL) {
		return;
	}
	if (! HttpGet("/disks", list, sizeof(list) - 1, &len)) {
		fprintf(stderr, "rm1-minivmac: library disks: can't reach %s:%s\n", DiskHost, DiskPort);
		return;
	}
	list[len] = 0;
	for (line = strtok_r((char *)list, "\n", &save); line != NULL;
		line = strtok_r(NULL, "\n", &save))
	{
		char *sp = strchr(line, ' ');
		unsigned long size;
		if (sp == NULL) {
			continue;
		}
		size = strtoul(line, NULL, 10);
		if (size == 0 || size > 0x7FFFFFFF) {
			continue;
		}
		if (! FirstFreeDisk(&d)) {
			fprintf(stderr, "rm1-minivmac: library disks: no drive left for %s\n", sp + 1);
			break;
		}
		RemoteNames[d] = strdup(sp + 1);
		RemoteSizes[d] = (ui5r)size;
		Drives[d] = NotAfileRef;
		DiskInsertNotify(d, trueblnr);
		fprintf(stderr, "rm1-minivmac: library disk %s (%lu KB, read only)\n", sp + 1, size / 1024);
	}
}

GLOBALOSGLUFUNC tMacErr vSonyTransfer(blnr IsWrite, ui3p Buffer,
	tDrive Drive_No, ui5r Sony_Start, ui5r Sony_Count,
	ui5r *Sony_ActCount)
{
	tMacErr err = mnvm_miscErr;
	FILE *refnum = Drives[Drive_No];
	ui5r NewSony_Count = 0;

	if (NULL != RemoteNames[Drive_No]) {
		return RemoteTransfer(IsWrite, Buffer, Drive_No, Sony_Start, Sony_Count, Sony_ActCount);
	}
	if (0 == fseek(refnum, Sony_Start, SEEK_SET)) {
		if (IsWrite) {
			NewSony_Count = fwrite(Buffer, 1, Sony_Count, refnum);
		} else {
			NewSony_Count = fread(Buffer, 1, Sony_Count, refnum);
		}
		if (NewSony_Count == Sony_Count) {
			err = mnvm_noErr;
		}
	}
	if (nullpr != Sony_ActCount) {
		*Sony_ActCount = NewSony_Count;
	}
	return err;
}

GLOBALOSGLUFUNC tMacErr vSonyGetSize(tDrive Drive_No, ui5r *Sony_Count)
{
	tMacErr err = mnvm_miscErr;
	FILE *refnum = Drives[Drive_No];
	long v;

	if (NULL != RemoteNames[Drive_No]) {
		*Sony_Count = RemoteSizes[Drive_No];
		return mnvm_noErr;
	}
	if (0 == fseek(refnum, 0, SEEK_END)) {
		v = ftell(refnum);
		if (v >= 0) {
			*Sony_Count = v;
			err = mnvm_noErr;
		}
	}
	return err;
}

LOCALFUNC tMacErr vSonyEject0(tDrive Drive_No, blnr deleteit)
{
	FILE *refnum = Drives[Drive_No];
	char *s = DriveNames[Drive_No];

	DiskEjectedNotify(Drive_No);
	if (NULL != RemoteNames[Drive_No]) {
		ForgetChunks(Drive_No);
		free(RemoteNames[Drive_No]);
		RemoteNames[Drive_No] = NULL;
		return mnvm_noErr;
	}
	fclose(refnum);
	Drives[Drive_No] = NotAfileRef;
	if (NULL != s) {
		if (deleteit) {
			remove(s);
		}
		free(s);
		DriveNames[Drive_No] = NULL;
	}
	return mnvm_noErr;
}

GLOBALOSGLUFUNC tMacErr vSonyEject(tDrive Drive_No)
{
	return vSonyEject0(Drive_No, falseblnr);
}

GLOBALOSGLUFUNC tMacErr vSonyEjectDelete(tDrive Drive_No)
{
	return vSonyEject0(Drive_No, trueblnr);
}

LOCALPROC UnInitDrives(void)
{
	tDrive i;

	for (i = 0; i < NumDrives; ++i) {
		if (vSonyIsInserted(i)) {
			(void) vSonyEject(i);
		}
	}
}

GLOBALOSGLUFUNC tMacErr vSonyGetName(tDrive Drive_No, tPbuf *r)
{
	char *drivepath = DriveNames[Drive_No];
	char *s;

	if (NULL != RemoteNames[Drive_No]) {
		return NativeTextToMacRomanPbuf(RemoteNames[Drive_No], r);
	}
	if (NULL == drivepath) {
		return mnvm_miscErr;
	}
	s = strrchr(drivepath, '/');
	return NativeTextToMacRomanPbuf((NULL == s) ? drivepath : s + 1, r);
}

LOCALFUNC blnr Sony_Insert0(FILE *refnum, blnr locked, char *drivepath)
{
	tDrive Drive_No;

	if (! FirstFreeDisk(&Drive_No)) {
		MacMsg(kStrTooManyImagesTitle, kStrTooManyImagesMessage, falseblnr);
		fclose(refnum);
		return falseblnr;
	}
	Drives[Drive_No] = refnum;
	DiskInsertNotify(Drive_No, locked);
	DriveNames[Drive_No] = strdup(drivepath);
	return trueblnr;
}

LOCALFUNC blnr Sony_Insert1(char *drivepath, blnr silentfail)
{
	blnr locked = falseblnr;
	FILE *refnum = fopen(drivepath, "rb+");

	if (NULL == refnum) {
		locked = trueblnr;
		refnum = fopen(drivepath, "rb");
	}
	if (NULL == refnum) {
		if (! silentfail) {
			MacMsg(kStrOpenFailTitle, kStrOpenFailMessage, falseblnr);
		}
		return falseblnr;
	}
	fprintf(stderr, "rm1-minivmac: %s%s\n", drivepath, locked ? " (read only)" : "");
	return Sony_Insert0(refnum, locked, drivepath);
}

LOCALFUNC blnr Sony_InsertIth(int i)
{
	char s[24];

	if ((i > 9) || ! FirstFreeDisk(nullpr)) {
		return falseblnr;
	}
	(void) snprintf(s, sizeof(s), "disk%d.dsk", i);
	return Sony_Insert1(s, trueblnr);
}

LOCALFUNC blnr LoadInitialImages(void)
{
	int i;

	for (i = 1; Sony_InsertIth(i); ++i) {
		/* stop at the first one missing */
	}
	return trueblnr;
}

LOCALFUNC blnr WriteZero(FILE *refnum, ui5b L)
{
	ui3b buffer[2048];
	ui5b i;

	memset(buffer, 0, sizeof(buffer));
	while (L > 0) {
		i = (L > sizeof(buffer)) ? sizeof(buffer) : L;
		if (fwrite(buffer, 1, i, refnum) != i) {
			return falseblnr;
		}
		L -= i;
	}
	return trueblnr;
}

LOCALPROC MakeNewDisk(ui5b L, char *drivepath)
{
	FILE *refnum = fopen(drivepath, "wb+");

	if (NULL == refnum) {
		MacMsg(kStrOpenFailTitle, kStrOpenFailMessage, falseblnr);
		return;
	}
	if (! WriteZero(refnum, L) || ! Sony_Insert0(refnum, falseblnr, drivepath)) {
		(void) remove(drivepath);
	}
}

LOCALPROC MakeNewDiskAtDefault(ui5b L)
{
	char s[ClStrMaxLength + 1];

	NativeStrFromCStr(s, "untitled.dsk");
	MakeNewDisk(L, s);
}

/* --- host clipboard: there is none --- */

GLOBALOSGLUFUNC tMacErr HTCEexport(tPbuf i)
{
	PbufDispose(i);
	return mnvm_noErr;
}

GLOBALOSGLUFUNC tMacErr HTCEimport(tPbuf *r)
{
	UnusedParam(r);
	return mnvm_miscErr;
}

/* --- ROM --- */

LOCALFUNC blnr LoadMacRom(void)
{
	FILE *f = fopen(RomFileName, "rb");
	size_t n;

	if (NULL == f) {
		SendState("error", "No ROM: put a Mac Plus ROM in the Mac folder as vMac.ROM");
		return falseblnr;
	}
	n = fread(ROM, 1, kROM_Size, f);
	fclose(f);
	if (kROM_Size != n) {
		SendState("error", "vMac.ROM is too short for a Mac Plus ROM (128 KB)");
		return falseblnr;
	}
	if (mnvm_noErr != ROM_IsValid()) {
		/* Mini vMac would wait for another ROM to be dropped on its window: there is none */
		SendState("error", "vMac.ROM isn't a Mac Plus ROM Mini vMac knows");
		return falseblnr;
	}
	return trueblnr;
}

/* --- time (as OSGLUXWN.c, microseconds) --- */

LOCALVAR ui5b TrueEmulatedTime = 0;

#include "DATE2SEC.h"

#define TicksPerSecond 1000000
#define MyInvTimeStep 16626 /* TicksPerSecond / 60.14742 */

LOCALVAR blnr HaveTimeDelta = falseblnr;
LOCALVAR ui5b TimeDelta;
LOCALVAR ui5b NewMacDateInSeconds;
LOCALVAR ui5b LastTimeSec;
LOCALVAR ui5b LastTimeUsec;
LOCALVAR ui5b NextTimeSec;
LOCALVAR ui5b NextTimeUsec;

LOCALPROC GetCurrentTicks(void)
{
	struct timeval t;

	gettimeofday(&t, NULL);
	if (! HaveTimeDelta) {
		time_t Current_Time;
		struct tm *s;

		(void) time(&Current_Time);
		s = localtime(&Current_Time);
		TimeDelta = Date2MacSeconds(s->tm_sec, s->tm_min, s->tm_hour,
			s->tm_mday, 1 + s->tm_mon, 1900 + s->tm_year) - t.tv_sec;
		HaveTimeDelta = trueblnr;
	}
	NewMacDateInSeconds = t.tv_sec + TimeDelta;
	LastTimeSec = (ui5b)t.tv_sec;
	LastTimeUsec = (ui5b)t.tv_usec;
}

LOCALPROC IncrNextTime(void)
{
	NextTimeUsec += MyInvTimeStep;
	if (NextTimeUsec >= TicksPerSecond) {
		NextTimeUsec -= TicksPerSecond;
		NextTimeSec += 1;
	}
}

LOCALPROC InitNextTime(void)
{
	NextTimeSec = LastTimeSec;
	NextTimeUsec = LastTimeUsec;
	IncrNextTime();
}

LOCALPROC StartUpTimeAdjust(void)
{
	GetCurrentTicks();
	InitNextTime();
}

LOCALFUNC si5b GetTimeDiff(void)
{
	return ((si5b)(LastTimeSec - NextTimeSec)) * TicksPerSecond
		+ ((si5b)(LastTimeUsec - NextTimeUsec));
}

LOCALPROC UpdateTrueEmulatedTime(void)
{
	si5b TimeDiff;

	GetCurrentTicks();
	TimeDiff = GetTimeDiff();
	if (TimeDiff >= 0) {
		if (TimeDiff > 16 * MyInvTimeStep) {
			/* emulation interrupted, forget it */
			++TrueEmulatedTime;
			InitNextTime();
		} else {
			do {
				++TrueEmulatedTime;
				IncrNextTime();
				TimeDiff -= MyInvTimeStep;
			} while (TimeDiff >= 0);
		}
	} else if (TimeDiff < - 16 * MyInvTimeStep) {
		/* clock goofed if ever get here, reset */
		InitNextTime();
	}
}

LOCALFUNC blnr CheckDateTime(void)
{
	if (CurMacDateInSeconds != NewMacDateInSeconds) {
		CurMacDateInSeconds = NewMacDateInSeconds;
		return trueblnr;
	}
	return falseblnr;
}

LOCALFUNC blnr InitLocationDat(void)
{
	GetCurrentTicks();
	CurMacDateInSeconds = NewMacDateInSeconds;
	return trueblnr;
}

/* --- messages --- */

LOCALPROC CheckSavedMacMsg(void)
{
	if (nullpr != SavedBriefMsg) {
		char briefMsg0[ClStrMaxLength + 1];
		char longMsg0[ClStrMaxLength + 1];

		NativeStrFromCStr(briefMsg0, SavedBriefMsg);
		NativeStrFromCStr(longMsg0, SavedLongMsg);
		fprintf(stderr, "rm1-minivmac: %s: %s\n", briefMsg0, longMsg0);
		SavedBriefMsg = nullpr;
	}
}

/* --- saved tasks (as OSGLUNDS.c) --- */

LOCALVAR blnr CurSpeedStopped = trueblnr;

LOCALPROC CheckForSavedTasks(void)
{
	if (MyEvtQNeedRecover) {
		MyEvtQNeedRecover = falseblnr;
		MyEvtQTryRecoverFromFull();
	}
	if (RequestMacOff) {
		RequestMacOff = falseblnr;
		ForceMacOff = trueblnr; /* the app decides when; disks are written as they go */
	}
	if (ForceMacOff) {
		return;
	}
	if (CurSpeedStopped != SpeedStopped) {
		CurSpeedStopped = ! CurSpeedStopped;
		if (! CurSpeedStopped) {
			StartUpTimeAdjust();
		}
	}
	if (vSonyNewDiskWanted) {
		if (vSonyNewDiskName != NotAPbuf) {
			ui3p NewDiskNameDat;
			if (MacRomanTextToNativePtr(vSonyNewDiskName, trueblnr, &NewDiskNameDat)) {
				MakeNewDisk(vSonyNewDiskSize, (char *)NewDiskNameDat);
				free(NewDiskNameDat);
			}
			PbufDispose(vSonyNewDiskName);
			vSonyNewDiskName = NotAPbuf;
		} else {
			MakeNewDiskAtDefault(vSonyNewDiskSize);
		}
		vSonyNewDiskWanted = falseblnr;
	}
	if ((nullpr != SavedBriefMsg) & ! MacMsgDisplayed) {
		MacMsgDisplayOn();
	}
	if (NeedWholeScreenDraw) {
		NeedWholeScreenDraw = falseblnr;
		ScreenChangedAll();
	}
}

/* --- main program flow --- */

GLOBALOSGLUFUNC blnr ExtraTimeNotOver(void)
{
	UpdateTrueEmulatedTime();
	return TrueEmulatedTime == OnTrueTime;
}

/* Sleep until the next tick is due, waking at once for input. */
LOCALPROC WaitForTimeOrInput(si5b usec)
{
	struct pollfd p;
	int ms = (usec + 999) / 1000;

	p.fd = 0;
	p.events = POLLIN;
	(void) poll(&p, 1, ms > 0 ? ms : 0);
}

GLOBALOSGLUPROC WaitForNextTick(void)
{
label_retry:
	ReadInput();
	CheckForSavedTasks();
	if (ForceMacOff) {
		return;
	}
	if (CurSpeedStopped) {
		MyDrawChangesAndClear();
		WaitForTimeOrInput(MyInvTimeStep);
		goto label_retry;
	}
	if (ExtraTimeNotOver()) {
		si5b TimeDiff = GetTimeDiff();
		if (TimeDiff < 0) {
			WaitForTimeOrInput(- TimeDiff);
		}
		goto label_retry;
	}
	(void) CheckDateTime();
	++TickCount;
	KeyDoDue();
	TypeDoDue();
	OnTrueTime = TrueEmulatedTime;
}

/* --- platform independent code can be thought of as going here --- */

#include "PROGMAIN.h"

LOCALPROC ReserveAllocAll(void)
{
	ReserveAllocOneBlock(&ROM, kROM_Size, 5, falseblnr);
	ReserveAllocOneBlock(&screencomparebuff, vMacScreenNumBytes, 5, trueblnr);
#if UseControlKeys
	ReserveAllocOneBlock(&CntrlDisplayBuff, vMacScreenNumBytes, 5, falseblnr);
#endif
	EmulationReserveAlloc();
}

LOCALFUNC blnr AllocMyMemory(void)
{
	uimr n;
	blnr IsOk = falseblnr;

	ReserveAllocOffset = 0;
	ReserveAllocBigBlock = nullpr;
	ReserveAllocAll();
	n = ReserveAllocOffset;
	ReserveAllocBigBlock = (ui3p)calloc(1, n);
	if (NULL == ReserveAllocBigBlock) {
		MacMsg(kStrOutOfMemTitle, kStrOutOfMemMessage, trueblnr);
	} else {
		ReserveAllocOffset = 0;
		ReserveAllocAll();
		IsOk = (n == ReserveAllocOffset);
	}
	return IsOk;
}

LOCALPROC UnallocMyMemory(void)
{
	if (nullpr != ReserveAllocBigBlock) {
		free((char *)ReserveAllocBigBlock);
	}
}

LOCALFUNC blnr ParseArgs(int argc, char **argv)
{
	int i;

	for (i = 1; i < argc; ++i) {
		if (0 == strcmp(argv[i], "--dir") && i + 1 < argc) {
			if (0 != chdir(argv[++i])) {
				fprintf(stderr, "rm1-minivmac: --dir %s: %s\n", argv[i], strerror(errno));
				SendState("error", "The Mac folder is missing");
				return falseblnr;
			}
		} else if (0 == strcmp(argv[i], "--speed") && i + 1 < argc) {
			SpeedValue = (ui3b)atoi(argv[++i]);
		} else if (0 == strcmp(argv[i], "--min-hold-ticks") && i + 1 < argc) {
			MinHoldTicks = atoi(argv[++i]);
		} else if (0 == strcmp(argv[i], "--disks-url") && i + 1 < argc) {
			if (! ParseDisksUrl(argv[++i])) {
				fprintf(stderr, "rm1-minivmac: --disks-url wants http://HOST:PORT\n");
				return falseblnr;
			}
		} else {
			fprintf(stderr, "usage: rm1-minivmac [--dir DIR] [--speed N] [--min-hold-ticks N] [--disks-url URL]\n");
			return falseblnr;
		}
	}
	return trueblnr;
}

int main(int argc, char **argv)
{
	SpeedValue = 0; /* 1x: games run at the speed they were made for */
	InitDrives();
	InitKeyCodes();
	(void) fcntl(0, F_SETFL, fcntl(0, F_GETFL) | O_NONBLOCK);
	if (ParseArgs(argc, argv)
		&& AllocMyMemory()
		&& LoadMacRom()
		&& LoadInitialImages()
		&& (LoadRemoteImages(), trueblnr)
		&& InitLocationDat()
		&& WaitForRom())
	{
		SendState("starting", "Starting the Mac…");
		ProgramMain();
	}
	if (MacMsgDisplayed) {
		MacMsgDisplayOff();
	}
	UnInitDrives();
	HttpClose();
	UnallocMyMemory();
	CheckSavedMacMsg();
	return 0;
}
