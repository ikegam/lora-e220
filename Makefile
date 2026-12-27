# make            build everything: the program, the web page, the pictures
# make check      all tests; no dongle needed
# make install    install e220 and its services on this PC, and restart lora0
# make clean      remove what was built, but not what is in git
# make maintainer-clean   also the pictures, which need d2 to come back
# One part only: make -C e220 check
SUBDIRS := docs e220 web test paper
include mk/subdirs.mk
