# make            figures and main.pdf (upLaTeX, d2, gnuplot, rsvg-convert, ruby)
# make check      length of the abstracts, references, figures
# The class ieicej.cls belongs to the IEICE and is not in git: it is downloaded
# once, into style/. Without the tools or the network, main.pdf stays as it is.
SUBDIRS := fig
include ../mk/subdirs.mk

ZIP := https://www.ieice.org/ftp/tex/ieicej/LaTeX2e/ieicej3.4b.zip
SHA := be1d983dc0d554c351912a49917967ea6454a689e89074367760b6fefd9a0e3a
TEX := TEXINPUTS=style: uplatex -interaction=nonstopmode -halt-on-error

all-local: main.pdf

style/ieicej.cls:
	mkdir -p style
	curl -fsSL -o style/ieicej.zip $(ZIP)
	echo "$(SHA)  style/ieicej.zip" | sha256sum -c -
	bsdtar -xf style/ieicej.zip -C style ieicej.cls
	touch $@

# fig/ brings these up to date.
FIGS := $(patsubst %.d2,%.pdf,$(wildcard fig/*.d2)) $(patsubst %.gp,%.pdf,$(wildcard fig/*.gp))
$(FIGS): all-in-fig ;

ifneq ($(and $(shell command -v uplatex),$(shell command -v dvipdfmx)),)
main.pdf: main.tex style/ieicej.cls ../exp/2026-12/photos/top.jpg $(FIGS)
	$(TEX) main.tex >/dev/null || { tail -30 main.log; exit 1; }
	$(TEX) main.tex >/dev/null
	$(TEX) main.tex >/dev/null
	dvipdfmx -q -o $@ main.dvi
else
main.pdf:
	@echo "no upLaTeX here: $@ stays as it is"
endif

check-local: main.pdf
	ruby check.rb

clean-local:
	rm -f main.aux main.log main.dvi main.out

maintainer-clean-local:
	rm -rf main.pdf style
