# *.d2 (drawings) and *.gp (measurements in ../data) -> PDF.
# The PDFs are in git: a PC without the tools keeps those.
D2 := $(patsubst %.d2,%.pdf,$(wildcard *.d2))
GP := $(patsubst %.gp,%.pdf,$(wildcard *.gp))

all: $(D2) $(GP)

ifneq ($(and $(shell command -v d2),$(shell command -v rsvg-convert)),)
%.pdf: %.d2
	d2 --theme 1 --pad 8 $< $*.svg
	rsvg-convert -f pdf -o $@ $*.svg
	rm -f $*.svg
else
%.pdf: %.d2
	@echo "no d2 or rsvg-convert here: $@ stays as it is"
endif

ifneq ($(and $(shell command -v gnuplot),$(shell command -v ruby)),)
../data/model.tsv ../data/overhead.tsv: ../airtime.rb ../data/stairs.tsv
	ruby ../airtime.rb ../data
%.pdf: %.gp style.inc $(wildcard ../data/*.tsv) ../data/model.tsv ../data/overhead.tsv
	gnuplot -e "out='$@'" style.inc $<
else
%.pdf: %.gp
	@echo "no gnuplot or ruby here: $@ stays as it is"
endif

check install clean:

maintainer-clean:
	rm -f $(D2) $(GP) ../data/model.tsv ../data/overhead.tsv

.PHONY: all check install clean maintainer-clean
