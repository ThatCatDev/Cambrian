package main

import (
	"bytes"
	"compress/gzip"
	"mime"
	"net/http"
	"os"
	"path"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// What is worth sending smaller. WebAssembly is the one that matters: an
// app, and what shows it in other browsers, is a third of its size
// compressed.
var compressible = map[string]bool{
	".wasm": true, ".page": true, ".pagec": true,
	".js": true, ".css": true, ".json": true, ".svg": true, ".html": true,
}

// smaller is a file compressed, and the file it was made from.
type smaller struct {
	bytes    []byte
	modified time.Time
	size     int64
}

// compressed sends the files of a folder gzipped to whoever says it can
// read that, and leaves every other request to next. Each file is
// compressed once, the first time it is asked for, and again if it has
// changed: compressing four megabytes well takes longer than sending them.
func compressed(folder string, next http.Handler) http.Handler {
	var guard sync.Mutex
	kept := map[string]smaller{}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// Said of every answer, so that nothing in between gives one
		// browser what was made for another.
		w.Header().Add("Vary", "Accept-Encoding")
		name := filepath.Join(folder, filepath.FromSlash(path.Clean("/"+r.URL.Path)))
		wanted := (r.Method == http.MethodGet || r.Method == http.MethodHead) &&
			compressible[filepath.Ext(name)] &&
			strings.Contains(r.Header.Get("Accept-Encoding"), "gzip") &&
			// A part of a file is a part of the file, not of its gzip.
			r.Header.Get("Range") == ""
		if !wanted {
			next.ServeHTTP(w, r)
			return
		}
		about, err := os.Stat(name)
		if err != nil || about.IsDir() {
			next.ServeHTTP(w, r)
			return
		}
		guard.Lock()
		made, have := kept[name]
		if !have || !made.modified.Equal(about.ModTime()) || made.size != about.Size() {
			made, err = compress(name, about)
			if err == nil {
				kept[name] = made
			}
		}
		guard.Unlock()
		if err != nil || len(made.bytes) >= int(about.Size()) {
			next.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Content-Encoding", "gzip")
		if w.Header().Get("Content-Type") == "" {
			// Told from the name: what is sent no longer looks like it.
			kind := mime.TypeByExtension(filepath.Ext(name))
			if kind == "" {
				kind = "application/octet-stream"
			}
			w.Header().Set("Content-Type", kind)
		}
		// ServeContent says how long it is, answers a browser that only
		// asks whether its copy is still good, and sends no body to HEAD.
		http.ServeContent(w, r, "", made.modified, bytes.NewReader(made.bytes))
	})
}

func compress(name string, about os.FileInfo) (smaller, error) {
	whole, err := os.ReadFile(name)
	if err != nil {
		return smaller{}, err
	}
	var out bytes.Buffer
	writer, _ := gzip.NewWriterLevel(&out, gzip.BestCompression)
	writer.Write(whole)
	if err := writer.Close(); err != nil {
		return smaller{}, err
	}
	return smaller{out.Bytes(), about.ModTime(), about.Size()}, nil
}
