import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import net.sf.okapi.common.LocaleId;
import net.sf.okapi.common.filters.IFilter;
import net.sf.okapi.common.filterwriter.XLIFFWriter;
import net.sf.okapi.common.resource.RawDocument;
import net.sf.okapi.filters.html.HtmlFilter;
import net.sf.okapi.filters.json.JSONFilter;

/** Times JSON or HTML to XLIFF in memory with the original, once the JIT has settled. */
public class Bench {
    public static void main(String[] args) throws Exception {
        for (String file : args) {
            boolean json = file.endsWith(".json");
            byte[] input = Files.readAllBytes(Path.of(file));
            long warmUntil = System.nanoTime() + 6_000_000_000L;
            int size = 0;
            while (System.nanoTime() < warmUntil) size = extract(input, json);
            long[] times = new long[Math.max(9, (int) Math.min(2000, 60_000_000L / Math.max(1, input.length)))];
            for (int i = 0; i < times.length; i++) {
                long start = System.nanoTime();
                extract(input, json);
                times[i] = System.nanoTime() - start;
            }
            Arrays.sort(times);
            double median = times[times.length / 2] / 1e6;
            System.out.printf("%s\t%d\t%d\t%.4f\t%.4f%n", file, input.length, size, times[0] / 1e6, median);
        }
    }

    static int extract(byte[] input, boolean json) throws Exception {
        // A filter that is used again keeps the text units of earlier documents.
        IFilter filter = json ? new JSONFilter() : new HtmlFilter();
        ByteArrayOutputStream output = new ByteArrayOutputStream(input.length * 3);
        XLIFFWriter writer = new XLIFFWriter();
        writer.getParameters().setPlaceholderMode(false);
        writer.getParameters().setCopySource(true);
        writer.setOutput(output);
        writer.setOptions(LocaleId.fromString("pl"), "UTF-8");
        filter.open(new RawDocument(new ByteArrayInputStream(input), "UTF-8", LocaleId.fromString("en"), LocaleId.fromString("pl")));
        while (filter.hasNext()) writer.handleEvent(filter.next());
        writer.close();
        filter.close();
        return output.size();
    }
}
