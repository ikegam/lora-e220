# Checks main.tex against the IEICE limits, and that nothing is missing.
tex = File.read('main.tex').gsub(/(?<!\\)%.*/, '')
bad = []
part = ->(env) { tex[/\\begin\{#{env}\}(.*?)\\end\{#{env}\}/m, 1].to_s.strip }
plain = part.('abstract').gsub(/\\[,;]/, '').gsub(/\\[a-z]+|[{}$\s]/, '')
bad << "abstract: #{plain.size} characters, at most 500" if plain.size > 500
words = part.('eabstract').split.size
bad << "English abstract: #{words} words, at most 100" if words > 100
keys = [part.('keyword').split('，').size, part.('ekeyword').split(',').size]
bad << "keywords: #{keys}, 4 or 5 in both" unless keys.uniq.size == 1 && (4..5).cover?(keys[0])
captions = tex.scan(/\\caption\{/).size
figures = tex.scan(/\\label\{(?:fig|tab):|^\\fig\{/).size
bad << 'a caption without English' unless captions == tex.scan(/\\ecaption\{/).size
cited = tex.scan(/\\cite\{([^}]*)\}/).flatten.flat_map { |c| c.split(',') }.uniq
items = tex.scan(/\\bibitem\{([^}]*)\}/).flatten
bad << "not cited: #{items - cited}" unless (items - cited).empty?
order = items.sort_by { |i| cited.index(i) || 99 }
bad << "references not in the order of citation: #{order}" unless order == items
labels = tex.scan(/\\label\{([^}]*)\}|\\fig\{[^}]*\}\{([^}]*)\}/).flatten.compact.reject { |l| l.start_with?('#') }
refs = tex.scan(/\\ref\{([^}]*)\}/).flatten
bad << "figures or tables never mentioned: #{labels.grep(/fig|tab/) - refs}" unless (labels.grep(/fig|tab/) - refs).empty?
bad << "unknown labels: #{refs - labels}" unless (refs - labels).empty?
log = File.exist?('main.log') ? File.read('main.log', encoding: 'BINARY') : ''
bad << 'undefined references in main.log' if log =~ /(Reference|Citation) `.*undefined/n
puts "abstract #{plain.size}/500 characters, #{words}/100 words, #{figures} figures and tables, #{items.size} references"
puts "still to fill in: #{File.read('main.tex').scan('TODO').size} places marked TODO"
abort bad.join("\n") unless bad.empty?
